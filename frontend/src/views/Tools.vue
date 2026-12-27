<script setup>
import { ref, onMounted, computed } from "vue";
import { api } from "../api.js";
import FillInput from "../components/FillInput.vue";

const tools = ref([]);
const showForm = ref(false);
const showDiscover = ref(false);
const showTest = ref(false);
const testResult = ref(null);
const editing = ref(null);
const discovering = ref(false);
const discovered = ref([]);
const discoverTimeout = ref(5);
const discoverHint = ref("");
const enumerating = ref(false);
const rtspTemplates = ref([]);

// Setup wizard
const showWizard = ref(false);
const wizardStep = ref(1); // 1: enter credentials  2: probing  3: show results
const wizardDevice = ref(null);
const wizardProbeResult = ref(null);
const wizardUsername = ref("admin");
const wizardPassword = ref("");
const wizardProbing = ref(false);
const wizardChannels = ref([]);
const wizardSelected = ref([]);
const wizardProbeLog = ref([]);
const showProbeLog = ref(false);

// Manual verification
const manualUrl = ref("");
const manualVerifying = ref(false);
const manualResult = ref(null);

// Local video -> mock RTSP stream
const showMock = ref(false);
const mockStatus = ref(null);
const mockBusy = ref(false);
const mockUploading = ref(false);
const mockFps = ref(15);
const mockPort = ref(8554);
const mockPath = ref("");

const form = ref({
  id: 0, tool_type: "rtsp_camera", name: "", endpoint: "", xaddr: "",
  location: "", username: "", password: "", channel: 1, brand: "", enabled: true,
});

async function load() {
  tools.value = await api.listTools();
}

async function loadTemplates() {
  try {
    rtspTemplates.value = await api.listRtspTemplates();
  } catch (e) {
    rtspTemplates.value = [];
  }
}

function addNew() {
  form.value = { id: 0, tool_type: "rtsp_camera", name: "", endpoint: "", xaddr: "", location: "", username: "", password: "", channel: 1, brand: "", enabled: true };
  editing.value = null;
  showForm.value = true;
}

function edit(t) {
  form.value = JSON.parse(JSON.stringify(t));
  if (!form.value.channel) form.value.channel = 1;
  if (!form.value.brand) form.value.brand = "";
  editing.value = t.id;
  showForm.value = true;
}

async function save() {
  try {
    if (editing.value) await api.updateTool(editing.value, form.value);
    else await api.addTool(form.value);
    showForm.value = false;
    await load();
  } catch (e) { alert("Save failed: " + e); }
}

async function remove(id) {
  if (!confirm("Delete this tool?")) return;
  try { await api.deleteTool(id); await load(); } catch (e) { alert(e); }
}

async function openDiscover() {
  showDiscover.value = true;
  discovered.value = [];
  await doDiscover();
}

async function doDiscover() {
  discovering.value = true;
  discoverHint.value = "";
  try {
    discovered.value = await api.discoverTools(discoverTimeout.value);
    if (!discovered.value.length) {
      discoverHint.value = "No RTSP devices found. Possible causes: 1) RTSP is not enabled on the device (port 554); 2) the device is not on the same subnet; 3) a firewall is blocking port 554. Consider adding the device manually.";
    }
  } catch (e) { alert("Scan failed: " + e); }
  finally { discovering.value = false; }
}

async function testTool(id) {
  try {
    testResult.value = null;
    showTest.value = true;
    const result = await api.testSnapshot(id);
    testResult.value = result;
  } catch (e) {
    alert("Test failed: " + e);
    showTest.value = false;
  }
}

function extractIp(str) {
  const m = str.match(/(\d+\.\d+\.\d+\.\d+)/);
  return m ? m[1] : "";
}

// ===================== Setup wizard =====================

function openWizard(device) {
  wizardDevice.value = device;
  wizardStep.value = 1;
  wizardProbeResult.value = null;
  wizardUsername.value = "admin";
  wizardPassword.value = "";
  wizardProbing.value = false;
  wizardChannels.value = [];
  wizardSelected.value = [];
  wizardProbeLog.value = [];
  showProbeLog.value = false;
  showWizard.value = true;
}

async function doProbe() {
  if (!wizardDevice.value) return;
  const ip = extractIp(wizardDevice.value.endpoint) || wizardDevice.value.endpoint;

  wizardStep.value = 2;
  wizardProbing.value = true;
  wizardChannels.value = [];

  try {
    const result = await api.probeDevice({
      ip,
      username: wizardUsername.value,
      password: wizardPassword.value,
    });

    wizardProbeResult.value = result;
    wizardChannels.value = result.channels || [];
    wizardProbeLog.value = result.probe_log || [];
    // Select all successful channels by default
    wizardSelected.value = wizardChannels.value
      .filter(c => c.success)
      .map(c => c.channel);
    wizardStep.value = 3;
  } catch (e) {
    alert("Probe failed: " + e);
    wizardStep.value = 1;
  } finally {
    wizardProbing.value = false;
  }
}

async function saveWizardTools() {
  const selected = wizardChannels.value.filter(c => wizardSelected.value.includes(c.channel));
  if (selected.length === 0) {
    alert("Please select at least one successfully verified channel");
    return;
  }

  const ip = wizardProbeResult.value.ip;
  const brand = wizardProbeResult.value.brand || "Unknown brand";

  for (const ch of selected) {
    const tool = {
      tool_type: "rtsp_camera",
      name: `${brand} ${ip} Channel ${ch.channel}`,
      endpoint: ch.url,
      xaddr: "",
      location: "",
      username: wizardUsername.value,
      password: wizardPassword.value,
      channel: ch.channel,
      brand: brand,
      enabled: true,
    };
    try {
      await api.addTool(tool);
    } catch (e) {
      console.error("Failed to save tool:", e);
    }
  }

  showWizard.value = false;
  await load();
}

function toggleSelect(channel) {
  const idx = wizardSelected.value.indexOf(channel);
  if (idx >= 0) {
    wizardSelected.value.splice(idx, 1);
  } else {
    wizardSelected.value.push(channel);
  }
}

async function verifyManualUrl() {
  if (!manualUrl.value) return;
  manualVerifying.value = true;
  manualResult.value = null;
  try {
    const result = await api.verifyRtspUrl({ url: manualUrl.value });
    manualResult.value = result;
  } catch (e) {
    manualResult.value = { success: false, error: e.message };
  } finally {
    manualVerifying.value = false;
  }
}

function saveManualTool() {
  if (!manualResult.value || !manualResult.value.success) return;
  const url = manualUrl.value;
  // Extract the channel number from the URL (if possible)
  const chMatch = url.match(/channel[=/](\d+)|ch(\d+)|Channels\/(\d+)|stream(\d+)|video(\d+)|\/(\d+)$/);
  const channel = chMatch ? parseInt(chMatch[1] || chMatch[2] || chMatch[3] || chMatch[4] || chMatch[5] || chMatch[6]) : 1;

  const tool = {
    tool_type: "rtsp_camera",
    name: `Manual ${extractIp(url) || 'Unknown IP'} Channel ${channel}`,
    endpoint: url,
    xaddr: "",
    location: "",
    username: wizardUsername.value,
    password: wizardPassword.value,
    channel: channel,
    brand: "manual",
    enabled: true,
  };
  api.addTool(tool).then(() => {
    showWizard.value = false;
    load();
  }).catch(e => alert("Save failed: " + e));
}

onMounted(() => {
  load();
  loadTemplates();
});

// ===================== Local video -> mock RTSP =====================

async function openMock() {
  showMock.value = true;
  await refreshMock();
}

async function refreshMock() {
  try {
    mockStatus.value = await api.getMockRtspStatus();
    if (mockStatus.value?.running) {
      mockPath.value = mockStatus.value.file_path || mockPath.value;
      mockFps.value = mockStatus.value.fps || mockFps.value;
      mockPort.value = mockStatus.value.port || mockPort.value;
    }
  } catch (e) {
    mockStatus.value = null;
  }
}

async function onMockFile(e) {
  const file = e.target.files?.[0];
  if (!file) return;
  mockUploading.value = true;
  try {
    const res = await api.uploadMockVideo(file);
    mockPath.value = res.file_path;
  } catch (err) {
    alert("Upload failed: " + err);
  } finally {
    mockUploading.value = false;
    e.target.value = "";
  }
}

async function startMock() {
  if (!mockPath.value.trim()) {
    alert("Please choose a local video file first");
    return;
  }
  mockBusy.value = true;
  try {
    mockStatus.value = await api.startMockRtsp({
      file_path: mockPath.value.trim(),
      port: Number(mockPort.value) || 8554,
      fps: Number(mockFps.value) || 15,
    });
  } catch (e) {
    alert("Start failed: " + e);
  } finally {
    mockBusy.value = false;
  }
}

async function stopMock() {
  mockBusy.value = true;
  try {
    mockStatus.value = await api.stopMockRtsp();
  } catch (e) {
    alert("Stop failed: " + e);
  } finally {
    mockBusy.value = false;
  }
}

function useMockAsTool() {
  if (!mockStatus.value?.rtsp_url) return;
  form.value = {
    id: 0,
    tool_type: "rtsp_camera",
    name: "Mock Video Camera",
    endpoint: mockStatus.value.rtsp_url,
    xaddr: "",
    location: "Local video mock",
    username: "",
    password: "",
    channel: 1,
    brand: "",
    enabled: true,
  };
  editing.value = null;
  showMock.value = false;
  showForm.value = true;
}
</script>

<template>
  <div>
    <header><h1>Device Access</h1><p class="sub">RTSP camera / NVR access — add, configure, and test snapshots</p></header>
    <section class="toolbar">
      <button @click="addNew">+ Add Tool</button>
      <button class="btn-secondary" @click="openDiscover">Scan LAN</button>
      <button class="btn-secondary" @click="openMock">Local Video → RTSP</button>
      <button class="btn-secondary" @click="load">Refresh</button>
    </section>

    <!-- Add / Edit form -->
    <div v-if="showForm" class="modal-overlay" @click.self="showForm = false">
      <div class="modal">
        <h3>{{ editing ? "Edit Tool" : "Add Tool" }}</h3>
        <div class="form-grid">
          <!-- Row 1: Name + Location -->
          <div class="field"><label>Name</label><input v-model="form.name" /></div>
          <div class="field"><label>Location</label><FillInput v-model="form.location" placeholder="e.g. Warehouse A - Rack Area" /></div>
          <!-- Row 2: RTSP URL -->
          <div class="field full">
            <label>RTSP URL</label>
            <FillInput v-model="form.endpoint" placeholder="rtsp://admin:pass@192.168.0.104:554/Streaming/Channels/101" />
          </div>
          <!-- Row 3: Username + Password -->
          <div class="field"><label>Username</label><FillInput v-model="form.username" placeholder="admin" autocomplete="off" /></div>
          <div class="field"><label>Password</label><input v-model="form.password" type="password" placeholder="Password" /></div>
        </div>
        <div class="modal-actions">
          <button @click="save">Save</button>
          <button class="btn-secondary" @click="showForm = false">Cancel</button>
        </div>
      </div>
    </div>

    <!-- Scan discovery modal -->
    <div v-if="showDiscover" class="modal-overlay" @click.self="showDiscover = false">
      <div class="modal modal-wide">
        <h3>Scan LAN for RTSP Devices</h3>
        <div class="toolbar" style="margin-bottom:12px; align-items:center;">
          <button :disabled="discovering" @click="doDiscover">{{ discovering ? "Scanning…" : "Rescan" }}</button>
          <div class="field" style="margin:0; flex-direction:row; align-items:center; gap:8px;">
            <label style="font-size:13px; color:#888;">Timeout</label>
            <select v-model="discoverTimeout" style="width:80px;">
              <option :value="3">3 s</option>
              <option :value="5">5 s</option>
              <option :value="10">10 s</option>
            </select>
          </div>
        </div>
        <div v-if="discoverHint" class="hint-box">{{ discoverHint }}</div>
        <div v-if="discovered.length" class="device-list">
          <div v-for="d in discovered" :key="d.endpoint" class="device-card">
            <div style="display:flex; align-items:center; justify-content:space-between;">
              <div>
                <div class="device-name">{{ d.name || "RTSP Device" }}</div>
                <div class="device-info">{{ d.endpoint }}</div>
              </div>
              <span class="badge badge-red">RTSP 554</span>
            </div>
            <div style="margin-top:10px; display:flex; gap:8px;">
              <button class="btn-small btn-wizard" @click="openWizard(d)">Setup Wizard</button>
            </div>
          </div>
        </div>
        <p v-else-if="!discovering" class="empty">No devices found</p>
      </div>
    </div>

    <!-- Setup wizard modal -->
    <div v-if="showWizard" class="modal-overlay" @click.self="showWizard = false">
      <div class="modal modal-wide">
        <h3>Device Setup Wizard — {{ extractIp(wizardDevice?.endpoint) }}</h3>

        <!-- Step 1: Enter credentials -->
        <div v-if="wizardStep === 1" class="wizard-step">
          <p style="margin-bottom:12px; color:#888; font-size:13px;">RTSP device detected. Enter the username and password to probe channels:</p>
          <div class="form-grid">
            <div class="field"><label>Username</label><FillInput v-model="wizardUsername" placeholder="admin" autocomplete="off" /></div>
            <div class="field"><label>Password</label><input v-model="wizardPassword" type="password" placeholder="Password" /></div>
          </div>
          <div class="modal-actions">
            <button @click="doProbe" :disabled="wizardProbing">{{ wizardProbing ? "Probing…" : "Probe Channels" }}</button>
            <button class="btn-secondary" @click="showWizard = false">Cancel</button>
          </div>
        </div>

        <!-- Step 2: Probing -->
        <div v-if="wizardStep === 2" class="wizard-step">
          <p class="empty">Trying multiple brand templates to verify channels, please wait…</p>
          <div class="progress-bar"><div class="progress-fill"></div></div>
          <p style="text-align:center; color:#888; font-size:12px; margin-top:8px;">Identify the brand first, then verify channels 1-16</p>
        </div>

        <!-- Step 3: Show channel results -->
        <div v-if="wizardStep === 3" class="wizard-step">
          <div style="margin-bottom:12px; display:flex; align-items:center; gap:8px; justify-content:space-between;">
            <span style="color:#888; font-size:13px;">
              Brand: <strong style="color:#e8e8e8;">{{ wizardProbeResult?.brand || 'Unknown' }}</strong> |
              Success: <strong style="color:var(--green);">{{ wizardChannels.filter(c=>c.success).length }}</strong> / {{ wizardChannels.length }} channels
            </span>
            <button class="btn-secondary" style="padding:4px 10px; font-size:12px;" @click="showProbeLog = !showProbeLog">
              {{ showProbeLog ? 'Hide' : 'View' }} probe log ({{ wizardProbeLog.length }})
            </button>
          </div>

          <!-- Probe log panel -->
          <div v-if="showProbeLog" style="max-height:300px; overflow-y:auto; background:#1a1a1a; border:1px solid #333; border-radius:8px; padding:10px; margin-bottom:12px;">
            <div v-for="(log, idx) in wizardProbeLog" :key="idx" style="font-size:11px; padding:4px 0; border-bottom:1px solid #222;">
              <span :style="log.success ? 'color:var(--green);' : 'color:#e74c3c;'">{{ log.success ? '✅' : '❌' }}</span>
              <span style="color:#888; margin-left:6px;">{{ log.pattern_name }}</span>
              <div style="color:#555; margin-left:20px; margin-top:2px;">{{ log.url }}</div>
              <div v-if="log.error" style="color:#c0392b; margin-left:20px; margin-top:2px;">{{ log.error }}</div>
            </div>
          </div>

          <div class="channel-grid">
            <div v-for="ch in wizardChannels" :key="ch.channel" class="channel-card" :class="{ 'card-success': ch.success, 'card-failed': !ch.success }">
              <div style="display:flex; align-items:center; gap:8px; margin-bottom:8px;">
                <input v-if="ch.success" type="checkbox" :checked="wizardSelected.includes(ch.channel)" @change="toggleSelect(ch.channel)" />
                <span class="device-name">Channel {{ ch.channel }}</span>
                <span v-if="ch.success" class="badge badge-green">Success</span>
                <span v-else class="badge badge-red">Failed</span>
              </div>
              <div v-if="ch.success && ch.snapshot_base64" class="snapshot-box">
                <img :src="'data:image/jpeg;base64,' + ch.snapshot_base64" />
              </div>
              <div v-if="!ch.success && ch.error" class="hint-box" style="margin-top:8px; font-size:11px; padding:6px 8px;">{{ ch.error }}</div>
            </div>
          </div>

          <div class="modal-actions">
            <button @click="saveWizardTools" :disabled="wizardSelected.length === 0">Save Selected ({{ wizardSelected.length }})</button>
            <button class="btn-secondary" @click="wizardStep = 1">Back to Credentials</button>
            <button class="btn-secondary" @click="showWizard = false">Close</button>
          </div>

          <!-- Manual verification fallback: shown when auto-detection fully fails -->
          <div v-if="wizardChannels.filter(c=>c.success).length === 0" style="margin-top:20px; padding:16px; background:#1a1a1a; border:1px solid #333; border-radius:8px;">
            <h4 style="margin:0 0 10px; color:#e8e8e8; font-size:14px;">Auto-detection failed — Manual verification</h4>
            <p style="color:#888; font-size:12px; margin-bottom:10px;">If you already know the device's RTSP URL, enter it below to verify:</p>
            <div style="display:flex; gap:8px; margin-bottom:10px;">
              <FillInput v-model="manualUrl" placeholder="rtsp://admin:pass@192.168.0.104:554/Streaming/Channels/101" style="flex:1;" />
              <button :disabled="manualVerifying || !manualUrl" @click="verifyManualUrl" style="white-space:nowrap;">{{ manualVerifying ? 'Verifying…' : 'Verify' }}</button>
            </div>
            <div v-if="manualResult" style="margin-top:10px;">
              <div v-if="manualResult.success" style="display:flex; align-items:flex-start; gap:10px;">
                <div style="flex:1;">
                  <div style="color:var(--green); font-size:13px; margin-bottom:6px;">✅ Verification successful</div>
                  <div class="snapshot-box" v-if="manualResult.snapshot_base64" style="max-width:200px;">
                    <img :src="'data:image/jpeg;base64,' + manualResult.snapshot_base64" />
                  </div>
                </div>
                <button @click="saveManualTool" style="margin-top:4px;">Save as Tool</button>
              </div>
              <div v-else style="color:#e74c3c; font-size:12px;">
                ❌ Verification failed: {{ manualResult.error || 'Unknown error' }}
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Test snapshot modal -->
    <div v-if="showTest" class="modal-overlay" @click.self="showTest = false">
      <div class="modal">
        <h3>Test Snapshot</h3>
        <div v-if="testResult" class="test-result">
          <p>Tool: {{ testResult.tool_name }}</p>
          <img v-if="testResult.image_base64" :src="'data:image/jpeg;base64,' + testResult.image_base64" style="max-width:100%; border-radius:8px; margin-top:12px;" />
        </div>
        <p v-else class="empty">Capturing…</p>
        <div class="modal-actions">
          <button class="btn-secondary" @click="showTest = false">Close</button>
        </div>
      </div>
    </div>

    <!-- Local video -> mock RTSP modal -->
    <div v-if="showMock" class="modal-overlay" @click.self="showMock = false">
      <div class="modal">
        <h3>Local Video → Mock RTSP Stream</h3>
        <p class="sub" style="margin-bottom:12px;">
          Play a local recording as an RTSP camera stream, so capture tests work without a real camera.
        </p>
        <div class="form-grid">
          <div class="field full">
            <label>Local video file</label>
            <input type="file" accept="video/*,.mp4,.mkv,.mov,.avi,.ts,.flv,.m4v" :disabled="mockUploading" @change="onMockFile" />
            <span v-if="mockUploading" class="mock-hint">Uploading…</span>
            <span v-else-if="mockPath" class="mock-hint">File: {{ mockPath }}</span>
          </div>
          <div class="field">
            <label>RTSP port</label>
            <input v-model.number="mockPort" type="number" min="1" max="65535" />
          </div>
          <div class="field">
            <label>Playback FPS</label>
            <input v-model.number="mockFps" type="number" min="1" max="60" />
          </div>
        </div>
        <div class="modal-actions mock-actions">
          <div>
            <span v-if="mockStatus?.running" class="badge badge-green">Running</span>
            <span v-else class="badge badge-gray">Stopped</span>
          </div>
          <div style="display:flex; gap:8px;">
            <button :disabled="mockBusy || mockUploading || !mockPath" @click="startMock">
              {{ mockStatus?.running ? "Restart" : "Start" }}
            </button>
            <button class="btn-secondary" :disabled="mockBusy || !mockStatus?.running" @click="stopMock">Stop</button>
            <button class="btn-secondary" @click="showMock = false">Close</button>
          </div>
        </div>
        <div v-if="mockStatus?.running" class="mock-url-box">
          <div class="info-row"><span class="info-label">RTSP URL:</span><span class="info-value">{{ mockStatus.rtsp_url }}</span></div>
          <div class="info-row"><span class="info-label">Stream:</span><span class="info-value">{{ mockStatus.frame_count }} frames · {{ mockStatus.fps }} fps</span></div>
          <div style="margin-top:10px;">
            <button class="btn-small btn-wizard" @click="useMockAsTool">Use as RTSP Tool</button>
          </div>
        </div>
      </div>
    </div>

    <!-- Tool list -->
    <div class="tool-list">
      <div v-for="t in tools" :key="t.id" class="tool-card">
        <div class="tool-header">
          <div>
            <span class="tool-name">{{ t.name }}</span>
            <span :class="['badge', t.enabled ? 'badge-green' : 'badge-gray']">{{ t.enabled ? "Enabled" : "Disabled" }}</span>
            <span class="badge badge-blue">{{ t.tool_type === 'rtsp_camera' ? 'RTSP' : 'ONVIF' }}</span>
          </div>
          <div class="tool-actions">
            <button class="btn-small" @click="testTool(t.id)">Test Snapshot</button>
            <button class="btn-small" @click="edit(t)">Edit</button>
            <button class="btn-small btn-danger" @click="remove(t.id)">Delete</button>
          </div>
        </div>
        <div class="tool-body">
          <div class="info-row"><span class="info-label">Endpoint:</span><span class="info-value">{{ t.endpoint }}</span></div>
          <div class="info-row"><span class="info-label">Location:</span><span class="info-value">{{ t.location || "-" }}</span></div>
          <div class="info-row"><span class="info-label">Username:</span><span class="info-value">{{ t.username || "None" }}</span></div>
          <div class="info-row"><span class="info-label">Channel:</span><span class="info-value">{{ t.channel || 1 }}</span></div>
        </div>
      </div>
    </div>
    <p v-if="!tools.length" class="empty">No tools yet</p>
  </div>
</template>

<style scoped>
header h1 { font-size: 20px; margin: 0 0 4px; }
.sub { color: #888; font-size: 13px; margin: 0 0 16px; }
.toolbar { display: flex; gap: 10px; margin-bottom: 16px; }
button { background: var(--green); color: #10240a; border: none; padding: 8px 16px; border-radius: 6px; font-weight: 600; cursor: pointer; }
button:disabled { opacity: 0.6; cursor: default; }
.btn-secondary { background: #3a3a3a; color: #e8e8e8; }
.btn-small { padding: 4px 10px; font-size: 12px; margin-right: 6px; }
.btn-danger { background: #8b2e2e; color: #fff; }
.btn-wizard { background: #2e5c8b; color: #fff; }
.modal-overlay { position: fixed; inset: 0; background: rgba(0,0,0,0.6); display: flex; align-items: center; justify-content: center; z-index: 100; overflow: auto; padding: 40px 0; }
.modal { background: var(--card-bg); border: 1px solid var(--border); border-radius: 12px; padding: 24px; width: 640px; max-width: 90vw; }
.modal-wide { width: 900px; }
.form-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin-top: 16px; }
.field { display: flex; flex-direction: column; gap: 4px; }
.field label { font-size: 12px; color: #888; }
.field input, .field select { background: #1e1e1e; border: 1px solid #3a3a3a; color: #e8e8e8; padding: 8px; border-radius: 6px; font-size: 13px; }
.field.full { grid-column: 1 / -1; }
.modal-actions { display: flex; gap: 10px; justify-content: flex-end; margin-top: 16px; }
.device-list { display: flex; flex-direction: column; gap: 8px; }
.device-card { background: #1e1e1e; border: 1px solid #3a3a3a; border-radius: 8px; padding: 12px; transition: border-color 0.15s; }
.device-card:hover { border-color: var(--green); }
.device-name { font-weight: 600; font-size: 14px; margin-bottom: 4px; }
.device-info { font-size: 12px; color: #888; }
.test-result { text-align: center; }
.tool-list { display: flex; flex-direction: column; gap: 12px; }
.tool-card { background: var(--card-bg); border: 1px solid var(--border); border-radius: 10px; padding: 16px; }
.tool-header { display: flex; justify-content: space-between; align-items: center; margin-bottom: 12px; }
.tool-name { font-weight: 600; font-size: 15px; margin-right: 10px; }
.tool-body { display: grid; grid-template-columns: 1fr; gap: 6px; }
.info-row { display: flex; gap: 6px; font-size: 13px; }
.info-label { color: #888; min-width: 80px; }
.info-value { color: #bbb; word-break: break-all; }
.badge { display: inline-block; padding: 2px 8px; border-radius: 4px; font-size: 12px; margin-right: 6px; }
.badge-green { background: rgba(124,179,66,0.2); color: var(--green); }
.badge-gray { background: #333; color: #888; }
.badge-blue { background: rgba(66,133,244,0.2); color: #4285f4; }
.badge-yellow { background: rgba(255,193,7,0.15); color: #ffc107; }
.badge-red { background: rgba(244,67,54,0.15); color: #f44336; }
.empty { color: #666; padding: 40px; text-align: center; }
.hint-box { background: rgba(255,193,7,0.1); border: 1px solid rgba(255,193,7,0.3); border-radius: 8px; padding: 12px 16px; font-size: 13px; color: #ffc107; margin-bottom: 16px; line-height: 1.6; }
.mock-hint { font-size: 12px; color: #888; word-break: break-all; }
.mock-actions { justify-content: space-between; align-items: center; }
.mock-url-box { margin-top: 14px; background: #1e1e1e; border: 1px solid #3a3a3a; border-radius: 8px; padding: 12px; }

/* Wizard styles */
.wizard-step { margin-top: 16px; }
.probe-info { background: #1e1e1e; border: 1px solid #3a3a3a; border-radius: 8px; padding: 12px 16px; }
.probe-info .info-row { margin-bottom: 6px; }
.probe-info .info-label { min-width: 80px; }
.card-success { border-color: rgba(124,179,66,0.5); }
.card-failed { border-color: rgba(244,67,54,0.3); opacity: 0.8; }
.progress-bar { width: 100%; height: 4px; background: #333; border-radius: 2px; overflow: hidden; margin-top: 16px; }
.progress-fill { height: 100%; background: var(--green); animation: progress 1.5s ease-in-out infinite; width: 30%; }
@keyframes progress {
  0% { transform: translateX(-100%); }
  100% { transform: translateX(400%); }
}

/* Channel grid */
.channel-grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 10px; max-height: 520px; overflow-y: auto; padding-right: 4px; }
.channel-card { background: #1e1e1e; border: 1px solid #3a3a3a; border-radius: 8px; padding: 10px; }
.snapshot-box { text-align: center; background: #151515; border-radius: 6px; padding: 4px; }
.snapshot-box img { max-width: 100%; max-height: 120px; border-radius: 4px; }

@media (max-width: 900px) {
  .channel-grid { grid-template-columns: repeat(2, 1fr); }
}
@media (max-width: 600px) {
  .channel-grid { grid-template-columns: 1fr; }
}
</style>
