<script setup>
import { ref, onMounted } from "vue";
import { api } from "../api.js";

const credentials = ref([]);
const showForm = ref(false);
const form = ref({ id: "", service: "", username: "", password: "" });

async function load() { credentials.value = await api.listCredentials(); }

function addNew() { form.value = { id: "", service: "", username: "", password: "" }; showForm.value = true; }

async function save() {
  try { await api.saveCredential(form.value); showForm.value = false; await load(); }
  catch (e) { alert("Save failed: " + e); }
}

async function remove(cred) {
  if (!confirm("Delete this credential?")) return;
  try { await api.deleteCredential(cred.id, cred.username); await load(); }
  catch (e) { alert("Delete failed: " + e); }
}

onMounted(load);
</script>

<template>
  <div>
    <header><h1>Credentials</h1><p class="sub">Camera login credentials (passwords stored in the system keychain)</p></header>
    <section class="toolbar">
      <button @click="addNew">+ Add Credential</button>
      <button class="btn-secondary" @click="load">Refresh</button>
    </section>

    <div v-if="showForm" class="modal-overlay" @click.self="showForm = false">
      <div class="modal">
        <h3>Add Credential</h3>
        <div class="form-grid">
          <div class="field"><label>Credential ID</label><input v-model="form.id" placeholder="e.g. cam-admin" /></div>
          <div class="field"><label>Service</label><input v-model="form.service" placeholder="e.g. hikvision" /></div>
          <div class="field"><label>Username</label><input v-model="form.username" placeholder="admin" /></div>
          <div class="field"><label>Password</label><input type="password" v-model="form.password" /></div>
        </div>
        <div class="modal-actions">
          <button @click="save">Save</button>
          <button class="btn-secondary" @click="showForm = false">Cancel</button>
        </div>
      </div>
    </div>

    <table class="data-table">
      <thead><tr><th>ID</th><th>Service</th><th>Username</th><th>Created At</th><th>Actions</th></tr></thead>
      <tbody>
        <tr v-for="c in credentials" :key="c.id">
          <td>{{ c.id }}</td>
          <td>{{ c.service }}</td>
          <td>{{ c.username }}</td>
          <td>{{ new Date(c.created_at).toLocaleString("en-US") }}</td>
          <td><button class="btn-small btn-danger" @click="remove(c)">Delete</button></td>
        </tr>
      </tbody>
    </table>
    <p v-if="!credentials.length" class="empty">No credentials yet</p>
  </div>
</template>

<style scoped>
header h1 { font-size: 20px; margin: 0 0 4px; }
.sub { color: #888; font-size: 13px; margin: 0 0 16px; }
.toolbar { display: flex; gap: 10px; margin-bottom: 16px; }
button { background: var(--green); color: #10240a; border: none; padding: 8px 16px; border-radius: 6px; font-weight: 600; cursor: pointer; }
.btn-secondary { background: #3a3a3a; color: #e8e8e8; }
.btn-small { padding: 4px 10px; font-size: 12px; }
.btn-danger { background: #8b2e2e; color: #fff; }
.modal-overlay { position: fixed; inset: 0; background: rgba(0,0,0,0.6); display: flex; align-items: center; justify-content: center; z-index: 100; }
.modal { background: var(--card-bg); border: 1px solid var(--border); border-radius: 12px; padding: 24px; width: 480px; max-width: 90vw; }
.form-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin: 16px 0; }
.field { display: flex; flex-direction: column; gap: 4px; }
.field label { font-size: 12px; color: #888; }
.field input { background: #1e1e1e; border: 1px solid #3a3a3a; color: #e8e8e8; padding: 8px; border-radius: 6px; }
.modal-actions { display: flex; gap: 10px; justify-content: flex-end; }
.data-table { width: 100%; border-collapse: collapse; font-size: 13px; }
.data-table th, .data-table td { padding: 10px 12px; text-align: left; border-bottom: 1px solid var(--border); }
.empty { color: #666; padding: 40px; text-align: center; }
</style>
