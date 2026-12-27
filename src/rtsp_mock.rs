//! 本地录像文件模拟 RTSP 摄像流。
//!
//! 用途：测试时没有真实摄像头，也可以把一段本地录像文件当成 RTSP 摄像头，
//! 让现有抓图链路（`fetch_snapshot_rtsp` 用 ffmpeg 拉 rtsp://）原样跑通。
//!
//! 工作方式：
//!   1. 用 ffmpeg 把本地录像转成 H264 Annex-B 裸流（优先 stream copy，不行则重编码）；
//!   2. 解析 NAL 单元并按帧分组，提取 SPS/PPS 生成 SDP；
//!   3. 在 127.0.0.1:<port> 起一个极简 RTSP/RTP 服务端（OPTIONS/DESCRIBE/SETUP/PLAY/TEARDOWN），
//!      PLAY 后按帧率用 RTP over TCP（interleaved）循环推送。

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex};

use crate::api::tool::ffmpeg_command;

const DEFAULT_PORT: u16 = 8554;
const DEFAULT_FPS: u32 = 15;
const RTP_MTU: usize = 1400;
const SSRC: u32 = 0x4544_4745; // "EDGE"

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct MockRtspStatus {
    pub running: bool,
    pub rtsp_url: String,
    pub port: u16,
    pub file_path: String,
    pub fps: u32,
    pub frame_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct MockServer {
    status: MockRtspStatus,
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

static SERVER: OnceLock<Mutex<Option<MockServer>>> = OnceLock::new();

fn server() -> &'static Mutex<Option<MockServer>> {
    SERVER.get_or_init(|| Mutex::new(None))
}

fn work_dir() -> PathBuf {
    let dir = dirs::cache_dir()
        .unwrap_or_else(|| std::env::temp_dir())
        .join("com.edgeagent.app/mock_rtsp");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 保存通过网页上传的本地录像文件，返回落盘路径
pub fn save_uploaded_video(bytes: &[u8], filename: &str) -> Result<String, String> {
    let base = std::path::Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("video.mp4");
    let safe: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    if safe.is_empty() || safe == "." || safe == ".." {
        return Err("invalid filename".to_string());
    }
    let dir = work_dir().join("uploads");
    std::fs::create_dir_all(&dir).map_err(|e| format!("create upload dir failed: {}", e))?;
    let path = dir.join(format!("{}_{}", chrono::Local::now().format("%Y%m%d_%H%M%S"), safe));
    std::fs::write(&path, bytes).map_err(|e| format!("save uploaded video failed: {}", e))?;
    Ok(path.to_string_lossy().to_string())
}

/// 当前模拟流状态
pub async fn status() -> MockRtspStatus {
    let guard = server().lock().await;
    match &*guard {
        Some(s) => s.status.clone(),
        None => MockRtspStatus::default(),
    }
}

/// 停止当前模拟流
pub async fn stop() {
    let mut guard = server().lock().await;
    if let Some(s) = guard.take() {
        let _ = s.shutdown.send(true);
        s.task.abort();
        log::info!("Mock RTSP stopped (port {})", s.status.port);
    }
}

/// 启动模拟流：把本地录像文件当作一路 RTSP 摄像流对外提供
pub async fn start(
    file_path: String,
    port: Option<u16>,
    fps: Option<u32>,
) -> Result<MockRtspStatus, String> {
    let file_path = file_path.trim().to_string();
    if file_path.is_empty() {
        return Err("file_path is required".to_string());
    }
    if !std::path::Path::new(&file_path).is_file() {
        return Err(format!("video file not found: {}", file_path));
    }
    let fps = fps.unwrap_or(DEFAULT_FPS).clamp(1, 60);
    let port = port.unwrap_or(DEFAULT_PORT);

    // 先停掉已有模拟流，保证单实例
    stop().await;

    // 1) 转成 H264 Annex-B 裸流
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f");
    let h264_path = work_dir().join(format!("feed_{}.h264", stamp));
    convert_to_h264(&file_path, &h264_path).await?;

    let data = std::fs::read(&h264_path)
        .map_err(|e| format!("failed to read converted h264: {}", e))?;
    let _ = std::fs::remove_file(&h264_path);

    let nals = split_annexb(&data);
    let frames = group_frames(&nals);
    if frames.is_empty() {
        return Err("no video frames found in the recording".to_string());
    }

    // 2) 提取 SPS/PPS 生成 SDP
    let sps = nals.iter().find(|n| n[0] & 0x1F == 7).cloned();
    let pps = nals.iter().find(|n| n[0] & 0x1F == 8).cloned();
    let (sps, pps) = match (sps, pps) {
        (Some(s), Some(p)) => (s, p),
        _ => return Err("recording is not H264 (no SPS/PPS found)".to_string()),
    };
    let profile = if sps.len() >= 4 {
        format!("{:02x}{:02x}{:02x}", sps[1], sps[2], sps[3])
    } else {
        "42e01f".to_string()
    };
    let sdp = build_sdp(&sps, &pps, &profile);

    // 3) 绑定端口并启动服务
    let listener = TcpListener::bind(("127.0.0.1", port)).await
        .map_err(|e| format!("failed to bind 127.0.0.1:{} ({})", port, e))?;
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let frames = Arc::new(frames);
    let sdp = Arc::new(sdp);
    let frame_count = frames.len();
    let frames_for_task = frames.clone();

    let accept_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                res = listener.accept() => {
                    match res {
                        Ok((stream, peer)) => {
                            log::info!("Mock RTSP client connected: {}", peer);
                            let f = frames_for_task.clone();
                            let s = sdp.clone();
                            let rx = shutdown_rx.clone();
                            tokio::spawn(async move {
                                handle_client(stream, f, s, fps, rx).await;
                            });
                        }
                        Err(e) => {
                            log::warn!("Mock RTSP accept error: {}", e);
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
            }
        }
    });

    let st = MockRtspStatus {
        running: true,
        rtsp_url: format!("rtsp://127.0.0.1:{}/mock", port),
        port,
        file_path,
        fps,
        frame_count,
        error: None,
    };

    let mut guard = server().lock().await;
    *guard = Some(MockServer {
        status: st.clone(),
        shutdown: shutdown_tx,
        task: accept_task,
    });
    log::info!("Mock RTSP started: {} ({} frames, {} fps)", st.rtsp_url, st.frame_count, st.fps);
    Ok(st)
}

/// 用 ffmpeg 把本地录像转成 H264 Annex-B 裸流：优先 copy，失败则重编码
async fn convert_to_h264(input: &str, out: &PathBuf) -> Result<(), String> {
    let out_str = out.to_string_lossy().to_string();

    // 尝试：h264 流直接 copy
    let copy_out = ffmpeg_command()
        .args([
            "-y", "-i", input,
            "-an",
            "-c:v", "copy",
            "-bsf:v", "h264_mp4toannexb",
            "-f", "h264", &out_str,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("ffmpeg execution failed: {}. Please make sure ffmpeg is installed", e))?;

    if copy_out.status.success() && out.metadata().map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(());
    }

    // 回退：重编码为 H264（baseline/主档均可，关闭 B 帧降低延迟）
    let encode_out = ffmpeg_command()
        .args([
            "-y", "-i", input,
            "-an",
            "-c:v", "libx264",
            "-preset", "veryfast",
            "-tune", "zerolatency",
            "-pix_fmt", "yuv420p",
            "-g", "15",
            "-f", "h264", &out_str,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("ffmpeg execution failed: {}", e))?;

    if !encode_out.status.success() {
        let err = String::from_utf8_lossy(&encode_out.stderr);
        return Err(format!("ffmpeg transcode failed: {}", tail(&err, 400)));
    }
    if !out.metadata().map(|m| m.len() > 0).unwrap_or(false) {
        return Err("ffmpeg produced an empty h264 stream".to_string());
    }
    Ok(())
}

fn tail(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.len() <= n { s.to_string() } else { s[s.len() - n..].to_string() }
}

// ===================== H264 解析 =====================

/// 按 Annex-B 起始码切分 NAL 单元（不含起始码与尾部填充 0）
fn split_annexb(data: &[u8]) -> Vec<Vec<u8>> {
    let mut nals = Vec::new();
    let n = data.len();
    let mut i = 0usize;
    let mut start: Option<usize> = None;
    while i + 2 < n {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            if let Some(s) = start {
                let mut end = i;
                while end > s && data[end - 1] == 0 { end -= 1; }
                if end > s { nals.push(data[s..end].to_vec()); }
            }
            start = Some(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    if let Some(s) = start {
        let mut end = n;
        while end > s && data[end - 1] == 0 { end -= 1; }
        if end > s { nals.push(data[s..end].to_vec()); }
    }
    nals
}

/// 把 NAL 按访问单元（帧）分组：SPS/PPS/SEI 归入随后的 VCL 帧；每个 VCL NAL 结束一帧
fn group_frames(nals: &[Vec<u8>]) -> Vec<Vec<Vec<u8>>> {
    let mut frames: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut cur: Vec<Vec<u8>> = Vec::new();
    for nal in nals {
        if nal.is_empty() { continue; }
        let t = nal[0] & 0x1F;
        cur.push(nal.clone());
        if t == 1 || t == 5 {
            frames.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() { frames.push(cur); }
    frames
}

// ===================== SDP / RTP =====================

fn build_sdp(sps: &[u8], pps: &[u8], profile: &str) -> String {
    let sprop = format!("{},{}", STANDARD.encode(sps), STANDARD.encode(pps));
    format!(
        "v=0\r\n\
         o=- 0 0 IN IP4 127.0.0.1\r\n\
         s=EdgeAgent Mock RTSP\r\n\
         c=IN IP4 127.0.0.1\r\n\
         t=0 0\r\n\
         m=video 0 RTP/AVP 96\r\n\
         a=rtpmap:96 H264/90000\r\n\
         a=fmtp:96 sprop-parameter-sets={}; profile-level-id={}; packetization-mode=1\r\n\
         a=control:streamid=0\r\n",
        sprop, profile
    )
}

fn rtp_packet(marker: bool, seq: u16, ts: u32, payload: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(12 + payload.len());
    pkt.push(0x80); // V=2, P=0, X=0, CC=0
    pkt.push((if marker { 0x80 } else { 0 }) | 96); // M | PT=96
    pkt.extend_from_slice(&seq.to_be_bytes());
    pkt.extend_from_slice(&ts.to_be_bytes());
    pkt.extend_from_slice(&SSRC.to_be_bytes());
    pkt.extend_from_slice(payload);
    pkt
}

/// 把一个 NAL 打成 RTP 包（大 NAL 用 FU-A 分片）；marker 仅置在帧的最后一个包
fn packetize_nal(nal: &[u8], seq: &mut u16, ts: u32, is_last_nal: bool) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let nalu_type = nal[0] & 0x1F;
    if nal.len() <= RTP_MTU {
        let marker = is_last_nal;
        out.push(rtp_packet(marker, *seq, ts, nal));
        *seq = seq.wrapping_add(1);
        return out;
    }
    // FU-A
    let fu_ind = (nal[0] & 0xE0) | 28;
    let body = &nal[1..];
    let mut offset = 0usize;
    let mut first = true;
    while offset < body.len() {
        let end = (offset + (RTP_MTU - 2)).min(body.len());
        let last = end >= body.len();
        let mut payload = Vec::with_capacity(2 + end - offset);
        payload.push(fu_ind);
        payload.push(
            (if first { 0x80 } else { 0 })
                | (if last { 0x40 } else { 0 })
                | nalu_type,
        );
        payload.extend_from_slice(&body[offset..end]);
        let marker = is_last_nal && last;
        out.push(rtp_packet(marker, *seq, ts, &payload));
        *seq = seq.wrapping_add(1);
        offset = end;
        first = false;
    }
    out
}

fn interleaved(channel: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + payload.len());
    v.push(b'$');
    v.push(channel);
    v.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

// ===================== RTSP 会话处理 =====================

async fn handle_client(
    stream: TcpStream,
    frames: Arc<Vec<Vec<Vec<u8>>>>,
    sdp: Arc<String>,
    fps: u32,
    mut shutdown: watch::Receiver<bool>,
) {
    let (read_half, write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut writer = write_half;
    let session_id = "12345678";
    let base_url = "rtsp://127.0.0.1/mock";
    let mut seq: u16 = 0;
    let mut ts: u32 = 0;
    let step_ts: u32 = 90000 / fps.max(1);

    loop {
        // 读一行请求
        let mut line = String::new();
        let n = match tokio::time::timeout(Duration::from_secs(60), reader.read_line(&mut line)).await {
            Ok(Ok(n)) => n,
            _ => break,
        };
        if n == 0 { break; }
        let line = line.trim_end().to_string();
        if line.is_empty() { continue; }

        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_uppercase();
        let _url = parts.next().unwrap_or("").to_string();

        // 读请求头直到空行
        let mut cseq = String::new();
        loop {
            let mut h = String::new();
            let hn = match reader.read_line(&mut h).await {
                Ok(n) => n,
                Err(_) => return,
            };
            if hn == 0 { return; }
            let ht = h.trim_end();
            if ht.is_empty() { break; }
            if let Some((k, v)) = ht.split_once(':') {
                if k.trim().eq_ignore_ascii_case("cseq") {
                    cseq = v.trim().to_string();
                }
            }
        }

        let resp = match method.as_str() {
            "OPTIONS" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {}\r\nPublic: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN, GET_PARAMETER\r\n\r\n",
                cseq
            ),
            "DESCRIBE" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {}\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{}",
                cseq,
                sdp.len(),
                sdp
            ),
            "SETUP" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {}\r\nTransport: RTP/AVP/TCP;unicast;interleaved=0-1\r\nSession: {}\r\n\r\n",
                cseq, session_id
            ),
            "PLAY" => {
                let resp = format!(
                    "RTSP/1.0 200 OK\r\nCSeq: {}\r\nSession: {}\r\nRTP-Info: url={}/streamid=0;seq=0;rtptime=0\r\n\r\n",
                    cseq, session_id, base_url
                );
                if writer.write_all(resp.as_bytes()).await.is_err() { break; }
                // 进入循环推流（直到客户端断开或服务停止）
                push_frames(
                    &mut writer, &frames, fps, &mut seq, &mut ts, step_ts, &mut shutdown,
                ).await;
                break;
            }
            "TEARDOWN" | "GET_PARAMETER" | "SET_PARAMETER" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {}\r\nSession: {}\r\n\r\n",
                cseq, session_id
            ),
            _ => format!("RTSP/1.0 200 OK\r\nCSeq: {}\r\n\r\n", cseq),
        };
        if writer.write_all(resp.as_bytes()).await.is_err() {
            break;
        }
    }
}

async fn push_frames(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    frames: &[Vec<Vec<u8>>],
    fps: u32,
    seq: &mut u16,
    ts: &mut u32,
    step_ts: u32,
    shutdown: &mut watch::Receiver<bool>,
) {
    let mut interval = tokio::time::interval(Duration::from_secs_f64(1.0 / fps.max(1) as f64));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut idx = 0usize;
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = interval.tick() => {
                let frame = &frames[idx];
                let last_idx = frame.len().saturating_sub(1);
                let mut batch = Vec::new();
                for (i, nal) in frame.iter().enumerate() {
                    let pkts = packetize_nal(nal, seq, *ts, i == last_idx);
                    for p in pkts {
                        batch.extend_from_slice(&interleaved(0, &p));
                    }
                }
                if writer.write_all(&batch).await.is_err() {
                    break;
                }
                *ts = ts.wrapping_add(step_ts);
                idx = (idx + 1) % frames.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_group_h264() {
        // 构造 SPS(7) PPS(8) IDR(5) P(1) 的最小 Annex-B 流
        let mut data = Vec::new();
        for nal in [
            vec![0x67u8, 0x64, 0x00, 0x16],
            vec![0x68u8, 0xeb],
            vec![0x65u8, 0x88, 0x84],
            vec![0x41u8, 0x9a, 0x11],
        ] {
            data.extend_from_slice(&[0, 0, 0, 1]);
            data.extend_from_slice(&nal);
        }
        let nals = split_annexb(&data);
        assert_eq!(nals.len(), 4);
        assert_eq!(nals[0][0] & 0x1F, 7);
        let frames = group_frames(&nals);
        assert_eq!(frames.len(), 2); // [SPS,PPS,IDR] + [P]
        assert_eq!(frames[0].len(), 3);
    }

    #[test]
    fn packetize_fu_a_sets_marker_only_on_last() {
        let big = vec![0x65u8; 3000];
        let mut seq = 10u16;
        let pkts = packetize_nal(&big, &mut seq, 90000, true);
        assert!(pkts.len() >= 3);
        for (i, p) in pkts.iter().enumerate() {
            let marker = (p[1] & 0x80) != 0;
            assert_eq!(marker, i == pkts.len() - 1);
            assert_eq!(p[12], 0x7c); // FU indicator (0x65 & 0xE0) | 28
        }
        assert_eq!(seq, 10 + pkts.len() as u16);
    }
}
