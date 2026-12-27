const API_BASE = "";

async function request(method, path, body) {
  const opts = {
    method,
    headers: { "Content-Type": "application/json" },
  };
  if (body) opts.body = JSON.stringify(body);

  const resp = await fetch(`${API_BASE}${path}`, opts);
  const data = await resp.json().catch(() => ({}));

  if (!resp.ok || !data.success) {
    throw new Error(data.error || `HTTP ${resp.status}`);
  }
  return data.data;
}

export const api = {
  // Tool discovery
  discoverTools: (timeout) => request("GET", `/api/tools/discover?timeout=${timeout}`),

  // Tool management
  listTools: () => request("GET", "/api/tools"),
  addTool: (tool) => request("POST", "/api/tools", tool),
  updateTool: (id, tool) => request("PUT", `/api/tools/${id}`, tool),
  deleteTool: (id) => request("DELETE", `/api/tools/${id}`),
  testSnapshot: (id) => request("POST", `/api/tools/${id}/snapshot`),
  listChannels: (id) => request("GET", `/api/tools/${id}/channels`),
  listRtspTemplates: () => request("GET", "/api/tools/rtsp-templates"),
  generateRtspUrl: (params) => request("POST", "/api/tools/rtsp-url", params),
  probeDevice: (params) => request("POST", "/api/tools/probe", params),
  verifyRtspUrl: (params) => request("POST", "/api/tools/verify-url", params),

  // Access configuration
  getAccess: () => request("GET", "/api/settings/access"),
  updateAccess: (cfg) => request("PUT", "/api/settings/access", cfg),
  getAccessStatus: () => request("GET", "/api/settings/access/status"),
  reconnectAccess: () => request("POST", "/api/settings/access/reconnect"),

  // Backend interaction console log
  getConsole: (after = 0, limit = 300) =>
    request("GET", `/api/console?after=${after}&limit=${limit}`),
  clearConsole: () => request("POST", "/api/console/clear"),

  // Local video -> mock RTSP stream (testing without real cameras)
  getMockRtspStatus: () => request("GET", "/api/mock-rtsp/status"),
  startMockRtsp: (params) => request("POST", "/api/mock-rtsp/start", params),
  stopMockRtsp: () => request("POST", "/api/mock-rtsp/stop"),
  uploadMockVideo: async (file) => {
    const resp = await fetch(`/api/mock-rtsp/upload?filename=${encodeURIComponent(file.name)}`, {
      method: "POST",
      headers: { "Content-Type": "application/octet-stream" },
      body: file,
    });
    const data = await resp.json().catch(() => ({}));
    if (!resp.ok || !data.success) {
      throw new Error(data.error || `HTTP ${resp.status}`);
    }
    return data.data;
  },
};
