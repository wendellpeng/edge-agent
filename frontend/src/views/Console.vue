<script setup>
import { ref, computed, onMounted, onUnmounted, nextTick } from "vue";
import { api } from "../api.js";

const entries = ref([]);
const lastSeq = ref(0);
const paused = ref(false);
const autoScroll = ref(true);
const loading = ref(false);
const serviceError = ref("");
const category = ref("all");
const onlyProblems = ref(false);
const keyword = ref("");
const expanded = ref({});
const listEl = ref(null);
let timer = null;

const categories = [
  { value: "all", label: "All" },
  { value: "upload", label: "Upload" },
  { value: "capture", label: "Capture" },
  { value: "poll", label: "Poll" },
  { value: "ack", label: "Ack" },
  { value: "heartbeat", label: "Heartbeat" },
  { value: "gateway", label: "Gateway" },
  { value: "system", label: "System" },
];

const filtered = computed(() =>
  entries.value.filter((e) => {
    if (category.value !== "all" && e.category !== category.value) return false;
    if (onlyProblems.value && e.level !== "error" && e.level !== "warn") return false;
    const kw = keyword.value.trim().toLowerCase();
    if (kw) {
      const hay = (e.title + " " + JSON.stringify(e.detail || {})).toLowerCase();
      if (!hay.includes(kw)) return false;
    }
    return true;
  })
);

const problemCount = computed(
  () => entries.value.filter((e) => e.level === "error" || e.level === "warn").length
);

function pretty(detail) {
  try {
    return JSON.stringify(detail, null, 2);
  } catch (_) {
    return String(detail);
  }
}

function toggle(seq) {
  expanded.value = { ...expanded.value, [seq]: !expanded.value[seq] };
}

function scrollToBottom() {
  nextTick(() => {
    const el = listEl.value;
    if (el) el.scrollTop = el.scrollHeight;
  });
}

async function poll() {
  if (paused.value) return;
  loading.value = true;
  try {
    const data = await api.getConsole(lastSeq.value, 300);
    serviceError.value = "";
    const list = data.entries || [];
    if (list.length) {
      if (lastSeq.value === 0) {
        entries.value = list;
      } else {
        entries.value = entries.value.concat(list);
        if (entries.value.length > 600) {
          entries.value = entries.value.slice(entries.value.length - 600);
        }
      }
      lastSeq.value = data.lastSeq || list[list.length - 1].seq;
      if (autoScroll.value) scrollToBottom();
    } else if (data.lastSeq) {
      lastSeq.value = Math.max(lastSeq.value, data.lastSeq);
    }
  } catch (e) {
    serviceError.value = e.message || "Console service unavailable";
  } finally {
    loading.value = false;
  }
}

async function clearLogs() {
  try {
    const data = await api.clearConsole();
    entries.value = [];
    expanded.value = {};
    if (data && data.lastSeq) lastSeq.value = data.lastSeq;
    await poll();
  } catch (e) {
    serviceError.value = e.message || "Clear failed";
  }
}

function togglePause() {
  paused.value = !paused.value;
  if (!paused.value) poll();
}

function scrollToLatest() {
  autoScroll.value = true;
  scrollToBottom();
}

onMounted(() => {
  poll();
  timer = setInterval(poll, 1000);
});
onUnmounted(() => {
  if (timer) clearInterval(timer);
});
</script>

<template>
  <div class="console-page">
    <header>
      <div class="head-row">
        <div>
          <h1>Backend Console</h1>
          <p class="sub">
            Live log of every request the agent sends to the gateway / WMS backend (poll, capture, upload,
            ack, heartbeat). Click a row to see request and response details.
          </p>
        </div>
        <div class="stream-state">
          <span :class="['live-dot', paused ? 'paused' : 'running']"></span>
          {{ paused ? "Paused" : loading ? "Fetching…" : "Live" }}
          <span class="seq">seq {{ lastSeq }}</span>
        </div>
      </div>
    </header>

    <div v-if="serviceError" class="toast-err">Console service error: {{ serviceError }}</div>

    <section class="toolbar">
      <div class="chips">
        <button
          v-for="c in categories"
          :key="c.value"
          type="button"
          :class="['chip', { active: category === c.value }]"
          @click="category = c.value"
        >
          {{ c.label }}
        </button>
      </div>
      <div class="controls">
        <input v-model="keyword" class="search" placeholder="Filter by keyword (url, command_id, error…)" />
        <label class="check">
          <input type="checkbox" v-model="onlyProblems" />
          Problems only ({{ problemCount }})
        </label>
        <button type="button" class="btn" @click="togglePause">{{ paused ? "Resume" : "Pause" }}</button>
        <button type="button" class="btn" @click="clearLogs">Clear</button>
        <button type="button" class="btn" @click="scrollToLatest">Latest</button>
      </div>
    </section>

    <section ref="listEl" class="log-panel">
      <div v-if="!filtered.length" class="empty">
        {{ entries.length ? "No entries match the current filter." : "No backend interaction logged yet." }}
      </div>
      <div v-for="e in filtered" :key="e.seq" :class="['log-row', 'lv-' + e.level]">
        <div class="log-line" @click="e.detail && toggle(e.seq)">
          <span class="time">{{ e.time }}</span>
          <span class="level">{{ e.level }}</span>
          <span class="cat">{{ e.category }}</span>
          <span class="title">{{ e.title }}</span>
          <span class="chevron" v-if="e.detail">{{ expanded[e.seq] ? "▾" : "▸" }}</span>
        </div>
        <pre v-if="expanded[e.seq] && e.detail" class="detail">{{ pretty(e.detail) }}</pre>
      </div>
    </section>
  </div>
</template>

<style scoped>
header h1 {
  font-size: 20px;
  margin: 0 0 4px;
}
.head-row {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 16px;
}
.sub {
  color: #888;
  font-size: 13px;
  margin: 0 0 14px;
  max-width: 720px;
  line-height: 1.5;
}
.stream-state {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  color: #bbb;
  padding-top: 4px;
  white-space: nowrap;
}
.seq {
  color: #666;
  margin-left: 6px;
}
.live-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  display: inline-block;
}
.live-dot.running {
  background: var(--green);
  box-shadow: 0 0 6px rgba(124, 179, 66, 0.7);
}
.live-dot.paused {
  background: #ffc107;
}
.toast-err {
  margin-bottom: 12px;
  background: rgba(244, 67, 54, 0.1);
  border: 1px solid rgba(244, 67, 54, 0.3);
  color: #ff8a80;
  border-radius: 6px;
  padding: 8px 12px;
  font-size: 12px;
}
.toolbar {
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 12px 14px;
  margin-bottom: 12px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.chip {
  background: #1e1e1e;
  border: 1px solid #3a3a3a;
  color: #aaa;
  border-radius: 14px;
  padding: 4px 12px;
  font-size: 12px;
  cursor: pointer;
}
.chip:hover {
  border-color: var(--green);
  color: #ddd;
}
.chip.active {
  background: rgba(124, 179, 66, 0.18);
  border-color: var(--green);
  color: var(--green);
  font-weight: 600;
}
.controls {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
.search {
  flex: 1;
  min-width: 200px;
  background: #1e1e1e;
  border: 1px solid #3a3a3a;
  color: #e8e8e8;
  padding: 7px 10px;
  border-radius: 6px;
  font-size: 12px;
}
.search:focus {
  outline: none;
  border-color: var(--green);
}
.check {
  display: flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: #bbb;
  white-space: nowrap;
}
.btn {
  background: #333;
  color: #ddd;
  border: none;
  border-radius: 6px;
  padding: 7px 14px;
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
}
.btn:hover {
  background: var(--green);
  color: #10240a;
}
.log-panel {
  background: #121212;
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 8px 0;
  height: calc(100vh - 300px);
  min-height: 300px;
  overflow: auto;
  font-family: "SF Mono", Menlo, Consolas, "Cascadia Mono", monospace;
}
.empty {
  color: #666;
  font-size: 13px;
  text-align: center;
  padding: 60px 0;
}
.log-row {
  border-left: 3px solid transparent;
  padding: 1px 12px;
}
.log-row:hover {
  background: rgba(255, 255, 255, 0.03);
}
.log-line {
  display: flex;
  align-items: baseline;
  gap: 10px;
  padding: 5px 0;
  font-size: 12px;
  cursor: pointer;
  line-height: 1.5;
}
.time {
  color: #6b7280;
  flex-shrink: 0;
  width: 78px;
}
.level {
  flex-shrink: 0;
  width: 54px;
  font-size: 10px;
  text-transform: uppercase;
  font-weight: 700;
  letter-spacing: 0.4px;
}
.cat {
  flex-shrink: 0;
  width: 62px;
  font-size: 10px;
  text-transform: uppercase;
  color: #8b96a5;
  border: 1px solid #2e3440;
  border-radius: 3px;
  text-align: center;
  padding: 0 3px;
}
.title {
  color: #d7dce2;
  word-break: break-all;
  flex: 1;
}
.chevron {
  color: #6b7280;
  flex-shrink: 0;
}
.lv-success {
  border-left-color: rgba(124, 179, 66, 0.55);
}
.lv-success .level {
  color: var(--green);
}
.lv-info {
  border-left-color: transparent;
}
.lv-info .level {
  color: #6aa3d6;
}
.lv-warn {
  border-left-color: rgba(255, 193, 7, 0.6);
}
.lv-warn .level {
  color: #ffc107;
}
.lv-error {
  border-left-color: rgba(244, 67, 54, 0.7);
  background: rgba(244, 67, 54, 0.05);
}
.lv-error .level {
  color: #f56c6c;
}
.lv-error .title {
  color: #ffb3ad;
}
.detail {
  margin: 2px 0 8px 88px;
  padding: 8px 10px;
  background: #1b1d22;
  border: 1px solid #2b2f36;
  border-radius: 6px;
  color: #b9c4d0;
  font-size: 11.5px;
  line-height: 1.55;
  white-space: pre-wrap;
  word-break: break-all;
  max-height: 320px;
  overflow: auto;
}
</style>
