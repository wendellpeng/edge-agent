<script setup>
import { ref, computed, onMounted, onUnmounted } from "vue";
import { api } from "../api.js";

const form = ref({
  ws_url: "",
  account: "",
  password: "",
  enabled: true,
  blur_enabled: true,
  gateway_login_enabled: false,
  gateway_api_base: "",
  gateway_account: "",
  gateway_password: "",
  warehouse_code: "",
});
const derivedApiBase = ref("");
const status = ref({
  state: "disconnected",
  connected: false,
  server_url: "",
  connected_at: null,
  last_heartbeat: null,
  last_error: null,
  reconnect_in_secs: null,
  messages_sent: 0,
  messages_received: 0,
});
const localHttpUrl = ref(window.location.origin);
const toolCount = ref(0);
const saving = ref(false);
const showPassword = ref(false);
const message = ref("");
const messageType = ref("");

let timer = null;

const statusMeta = computed(() => {
  switch (status.value.state) {
    case "connected":
      return { label: "Connected", cls: "dot-green", badge: "badge-green" };
    case "connecting":
      return { label: "Connecting", cls: "dot-yellow", badge: "badge-yellow" };
    case "auth_failed":
      return { label: "Auth Failed", cls: "dot-red", badge: "badge-red" };
    default:
      return { label: "Disconnected", cls: "dot-gray", badge: "badge-gray" };
  }
});

const saved = computed(() => form.value.ws_url.trim() !== "");

function notify(text, type = "ok") {
  message.value = text;
  messageType.value = type;
  setTimeout(() => { if (message.value === text) message.value = ""; }, 3500);
}

async function load() {
  try {
    const data = await api.getAccess();
    form.value = {
      ws_url: data.ws_url || "",
      account: data.account || "",
      password: data.password || "",
      enabled: data.enabled !== false,
      blur_enabled: data.blur_enabled !== false,
      gateway_login_enabled: data.gateway_login_enabled === true,
      gateway_api_base: data.gateway_api_base || "",
      gateway_account: data.gateway_account || "",
      gateway_password: data.gateway_password || "",
      warehouse_code: data.warehouse_code || "",
    };
    derivedApiBase.value = data.derived_api_base || "";
    status.value = data.status || status.value;
    if (data.local_http_url) localHttpUrl.value = data.local_http_url;
  } catch (e) {
    notify("Failed to load configuration: " + e.message, "err");
  }
  try {
    const tools = await api.listTools();
    toolCount.value = tools.length;
  } catch (_) {}
}

async function refreshStatus() {
  try {
    status.value = await api.getAccessStatus();
  } catch (_) {}
}

async function save() {
  if (!form.value.ws_url.trim()) {
    notify("Please enter the cloud API base URL", "err");
    return;
  }
  saving.value = true;
  try {
    const data = await api.updateAccess({
      ws_url: form.value.ws_url.trim(),
      account: form.value.account.trim(),
      password: form.value.password,
      enabled: form.value.enabled,
      blur_enabled: form.value.blur_enabled,
      gateway_login_enabled: form.value.gateway_login_enabled,
      gateway_api_base: form.value.gateway_api_base.trim(),
      gateway_account: form.value.gateway_account.trim(),
      gateway_password: form.value.gateway_password,
      warehouse_code: form.value.warehouse_code.trim(),
    });
    form.value = {
      ws_url: data.ws_url || "",
      account: data.account || "",
      password: data.password || "",
      enabled: data.enabled !== false,
      blur_enabled: data.blur_enabled !== false,
      gateway_login_enabled: data.gateway_login_enabled === true,
      gateway_api_base: data.gateway_api_base || "",
      gateway_account: data.gateway_account || "",
      gateway_password: data.gateway_password || "",
      warehouse_code: data.warehouse_code || "",
    };
    derivedApiBase.value = data.derived_api_base || "";
    status.value = data.status || status.value;
    notify("Configuration saved");
  } catch (e) {
    notify("Save failed: " + e.message, "err");
  } finally {
    saving.value = false;
  }
}

async function reconnect() {
  try {
    status.value = await api.reconnectAccess();
    notify("Reconnecting…");
  } catch (e) {
    notify("Reconnect failed: " + e.message, "err");
  }
}

function formatTime(v) {
  if (!v) return "-";
  return v.replace("T", " ").slice(0, 19);
}

onMounted(() => {
  load();
  timer = setInterval(refreshStatus, 2000);
});
onUnmounted(() => {
  if (timer) clearInterval(timer);
});
</script>

<template>
  <div>
    <header>
      <h1>Access Configuration</h1>
      <p class="sub">Poll the cloud backend over HTTP to receive capture commands and upload snapshots</p>
    </header>

    <div v-if="message" :class="['toast', messageType === 'err' ? 'toast-err' : 'toast-ok']">
      {{ message }}
    </div>

    <!-- Connection status -->
    <section class="card status-card">
      <div class="status-head">
        <div class="status-title">
          <span :class="['dot', statusMeta.cls]"></span>
          <strong>Polling Status</strong>
          <span :class="['badge', statusMeta.badge]">{{ statusMeta.label }}</span>
        </div>
        <button class="btn-secondary" @click="reconnect" :disabled="!saved">Reconnect</button>
      </div>
      <div class="status-grid">
        <div class="kv"><span class="k">API Base</span><span class="v">{{ status.server_url || form.ws_url || "-" }}</span></div>
        <div class="kv"><span class="k">Connected at</span><span class="v">{{ formatTime(status.connected_at) }}</span></div>
        <div class="kv"><span class="k">Last heartbeat</span><span class="v">{{ formatTime(status.last_heartbeat) }}</span></div>
        <div class="kv"><span class="k">Next retry</span><span class="v">{{ status.reconnect_in_secs ? status.reconnect_in_secs + " s" : "-" }}</span></div>
      </div>
      <div v-if="status.last_error" class="error-box">Last error: {{ status.last_error }}</div>
    </section>

    <!-- Cloud HTTP polling config -->
    <section class="card">
      <h3>Cloud Backend</h3>
      <p class="hint">The agent polls your Java backend over HTTP every 3 seconds, pulls pending commands, and posts results back. Legacy ws(s):// URLs are converted automatically.</p>
      <div class="form-grid">
        <div class="field full">
          <label>Cloud API Base URL</label>
          <input v-model="form.ws_url" placeholder="https://paas-portal.sgptest.zoomlion.com/api/wms/wms-dev-api/wms" />
        </div>
        <div class="field">
          <label>Access Account</label>
          <input v-model="form.account" placeholder="agent-account" />
        </div>
        <div class="field">
          <label>Access Password</label>
          <div class="input-wrap">
            <input v-model="form.password" :type="showPassword ? 'text' : 'password'" placeholder="Password" />
            <button type="button" class="eye" @click="showPassword = !showPassword">{{ showPassword ? "Hide" : "Show" }}</button>
          </div>
        </div>
        <div class="field">
          <label>Warehouse Code (optional)</label>
          <input v-model="form.warehouse_code" placeholder="e.g. WH001" />
        </div>
      </div>
      <div class="toggle-row">
        <label class="switch">
          <input type="checkbox" v-model="form.enabled" />
          <span class="slider"></span>
        </label>
        <span>Enable connection (auto-reconnect when enabled)</span>
      </div>
      <div class="toggle-row">
        <label class="switch">
          <input type="checkbox" v-model="form.blur_enabled" />
          <span class="slider"></span>
        </label>
        <span>Blur faces and OCR text before uploading snapshots (privacy protection)</span>
      </div>
      <div class="actions">
        <button @click="save" :disabled="saving">{{ saving ? "Saving…" : "Save & Connect" }}</button>
      </div>
    </section>

    <!-- Portal gateway login -->
    <section class="card">
      <h3>Gateway Login (PaaS Portal)</h3>
      <p class="hint">Log in with your portal account to obtain a session token. The token is sent as the x-user-token header on polling, ack, heartbeat and snapshot uploads. Leave the API base empty to derive it from the Cloud API Base URL.</p>
      <div class="toggle-row" style="margin-top:0">
        <label class="switch">
          <input type="checkbox" v-model="form.gateway_login_enabled" />
          <span class="slider"></span>
        </label>
        <span>Reuse portal gateway login (x-user-token authentication)</span>
      </div>
      <div class="form-grid" style="margin-top:16px">
        <div class="field full">
          <label>Gateway API Base URL</label>
          <input v-model="form.gateway_api_base" :placeholder="derivedApiBase ? 'Default: ' + derivedApiBase : 'https://paas-portal.sgptest.zoomlion.com/api'" />
        </div>
        <div class="field">
          <label>Gateway Account</label>
          <input v-model="form.gateway_account" placeholder="Portal username" />
        </div>
        <div class="field">
          <label>Gateway Password</label>
          <div class="input-wrap">
            <input v-model="form.gateway_password" :type="showPassword ? 'text' : 'password'" placeholder="Portal password" />
            <button type="button" class="eye" @click="showPassword = !showPassword">{{ showPassword ? "Hide" : "Show" }}</button>
          </div>
        </div>
      </div>
      <div class="actions">
        <button @click="save" :disabled="saving">{{ saving ? "Saving…" : "Save & Connect" }}</button>
      </div>
    </section>

    <!-- Local service info -->
    <section class="card">
      <h3>Local Service</h3>
      <div class="status-grid">
        <div class="kv"><span class="k">Console URL</span><span class="v">{{ localHttpUrl }}</span></div>
        <div class="kv"><span class="k">Configured cameras</span><span class="v">{{ toolCount }}</span></div>
        <div class="kv"><span class="k">Messages sent / received</span><span class="v">{{ status.messages_sent || 0 }} / {{ status.messages_received || 0 }}</span></div>
      </div>
      <div class="proto">
        <div class="proto-title">Polling protocol</div>
        <code>GET /edgeAgent/commands/poll  →  {"commands":[{"type":"capture","command_id":"cap-1","tool_id":1,"upload_url":"https://.../edgeAgent/uploads"}]}</code>
        <code>POST /edgeAgent/commands/ack  →  {"type":"snapshot_result","command_id":"cap-1",...}</code>
        <code>POST /edgeAgent/heartbeat     →  {"client_id":"...","warehouse_code":"...","version":"..."}</code>
        <p>Every request carries HTTP Basic (access account/password) plus the gateway x-user-token when enabled. Upload uses HTTP POST with the JPEG body and X-Command-Id / X-Tool-Id / X-Filename headers. Faces and text regions are locally detected and blurred before upload; detection counts are reported in blur_stats.</p>
      </div>
    </section>
  </div>
</template>

<style scoped>
header h1 { font-size: 20px; margin: 0 0 4px; }
.sub { color: #888; font-size: 13px; margin: 0 0 18px; }
.card { background: var(--card-bg); border: 1px solid var(--border); border-radius: 10px; padding: 18px 20px; margin-bottom: 16px; }
.card h3 { font-size: 15px; margin: 0 0 8px; }
.hint { color: #888; font-size: 12px; margin: 0 0 16px; line-height: 1.6; }
button { background: var(--green); color: #10240a; border: none; padding: 8px 16px; border-radius: 6px; font-weight: 600; cursor: pointer; font-size: 13px; }
button:disabled { opacity: 0.55; cursor: default; }
.btn-secondary { background: #3a3a3a; color: #e8e8e8; }
.status-head { display: flex; align-items: center; justify-content: space-between; margin-bottom: 16px; }
.status-title { display: flex; align-items: center; gap: 10px; font-size: 14px; }
.dot { width: 10px; height: 10px; border-radius: 50%; display: inline-block; }
.dot-green { background: var(--green); box-shadow: 0 0 8px rgba(124,179,66,0.6); }
.dot-yellow { background: #ffc107; }
.dot-red { background: #f44336; }
.dot-gray { background: #666; }
.status-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 10px 24px; }
.kv { display: flex; gap: 10px; font-size: 13px; align-items: baseline; }
.k { color: #888; min-width: 110px; }
.v { color: #ccc; word-break: break-all; }
.error-box { margin-top: 14px; background: rgba(244,67,54,0.1); border: 1px solid rgba(244,67,54,0.3); color: #ff8a80; border-radius: 6px; padding: 10px 12px; font-size: 12px; }
.form-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 14px; }
.field { display: flex; flex-direction: column; gap: 5px; }
.field.full { grid-column: 1 / -1; }
.field label { font-size: 12px; color: #888; }
.field input { background: #1e1e1e; border: 1px solid #3a3a3a; color: #e8e8e8; padding: 9px 10px; border-radius: 6px; font-size: 13px; width: 100%; }
.field input:focus { outline: none; border-color: var(--green); }
.input-wrap { position: relative; }
.input-wrap input { padding-right: 60px; }
.eye { position: absolute; right: 6px; top: 50%; transform: translateY(-50%); background: #333; color: #bbb; padding: 4px 8px; font-size: 11px; font-weight: 500; }
.toggle-row { display: flex; align-items: center; gap: 10px; margin-top: 18px; font-size: 13px; color: #bbb; }
.switch { position: relative; display: inline-block; width: 36px; height: 20px; }
.switch input { opacity: 0; width: 0; height: 0; }
.slider { position: absolute; cursor: pointer; inset: 0; background: #444; border-radius: 20px; transition: .2s; }
.slider:before { position: absolute; content: ""; height: 14px; width: 14px; left: 3px; bottom: 3px; background: #fff; border-radius: 50%; transition: .2s; }
.switch input:checked + .slider { background: var(--green); }
.switch input:checked + .slider:before { transform: translateX(16px); }
.actions { display: flex; justify-content: flex-end; margin-top: 18px; }
.badge { display: inline-block; padding: 2px 8px; border-radius: 4px; font-size: 12px; }
.badge-green { background: rgba(124,179,66,0.2); color: var(--green); }
.badge-gray { background: #333; color: #888; }
.badge-yellow { background: rgba(255,193,7,0.15); color: #ffc107; }
.badge-red { background: rgba(244,67,54,0.15); color: #f44336; }
.toast { padding: 10px 14px; border-radius: 6px; font-size: 13px; margin-bottom: 14px; }
.toast-ok { background: rgba(124,179,66,0.15); border: 1px solid rgba(124,179,66,0.4); color: var(--green); }
.toast-err { background: rgba(244,67,54,0.1); border: 1px solid rgba(244,67,54,0.3); color: #ff8a80; }
.proto { margin-top: 16px; background: #1a1a1a; border: 1px solid #333; border-radius: 8px; padding: 12px 14px; }
.proto-title { font-size: 12px; color: #888; margin-bottom: 8px; }
.proto code { display: block; color: var(--green); font-size: 12px; word-break: break-all; }
.proto p { color: #888; font-size: 12px; margin: 8px 0 0; line-height: 1.6; }
@media (max-width: 720px) {
  .status-grid, .form-grid { grid-template-columns: 1fr; }
}
</style>
