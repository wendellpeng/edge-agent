<script setup>
import { computed } from "vue";

const props = defineProps({
  modelValue: { type: String, default: "" },
  placeholder: { type: String, default: "" },
  type: { type: String, default: "text" },
  autocomplete: { type: String, default: "" },
});
const emit = defineEmits(["update:modelValue"]);

const filled = computed(() => props.placeholder && props.modelValue === props.placeholder);

function onInput(e) {
  emit("update:modelValue", e.target.value);
}

function fill() {
  if (!props.placeholder) return;
  emit("update:modelValue", filled.value ? "" : props.placeholder);
}
</script>

<template>
  <span class="fill-input">
    <input
      :value="modelValue"
      :type="type"
      :placeholder="placeholder"
      :autocomplete="autocomplete || undefined"
      @input="onInput"
    />
    <button
      v-if="placeholder"
      type="button"
      class="fill-btn"
      :class="{ active: filled }"
      :title="filled ? 'Clear the example value' : 'Fill the placeholder example: ' + placeholder"
      @click="fill"
    >
      {{ filled ? "Clear" : "Fill" }}
    </button>
  </span>
</template>

<style scoped>
.fill-input {
  position: relative;
  display: block;
  width: 100%;
}
.fill-input input {
  width: 100%;
  box-sizing: border-box;
  background: #1e1e1e;
  border: 1px solid #3a3a3a;
  color: #e8e8e8;
  padding: 8px 52px 8px 9px;
  border-radius: 6px;
  font-size: 13px;
}
.fill-input input:focus {
  outline: none;
  border-color: var(--green);
}
.fill-btn {
  position: absolute;
  right: 4px;
  top: 50%;
  transform: translateY(-50%);
  background: #333;
  color: #9ccc65;
  border: 1px solid transparent;
  border-radius: 4px;
  font-size: 11px;
  font-weight: 600;
  padding: 3px 6px;
  cursor: pointer;
  line-height: 1.4;
}
.fill-btn:hover {
  background: var(--green);
  color: #10240a;
}
.fill-btn.active {
  background: rgba(124, 179, 66, 0.22);
  color: var(--green);
}
</style>
