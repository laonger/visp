<script setup lang="ts">
import { ref, watch, nextTick } from 'vue'

export interface SelectionOption {
  label: string
  description?: string
  value: string
}

const props = defineProps<{
  show: boolean
  title: string
  options: SelectionOption[]
}>()

const emit = defineEmits<{
  (e: 'select', value: string): void
  (e: 'close'): void
}>()

const selectedIndex = ref(0)
const listRef = ref<HTMLDivElement | null>(null)

watch(() => props.options, () => {
  selectedIndex.value = 0
})

watch(() => props.show, (show) => {
  if (show) selectedIndex.value = 0
})

function moveUp() {
  if (props.options.length === 0) return
  selectedIndex.value = selectedIndex.value > 0
    ? selectedIndex.value - 1
    : props.options.length - 1
  scrollIntoView()
}

function moveDown() {
  if (props.options.length === 0) return
  selectedIndex.value = selectedIndex.value < props.options.length - 1
    ? selectedIndex.value + 1
    : 0
  scrollIntoView()
}

function confirm() {
  if (props.options.length === 0) return
  emit('select', props.options[selectedIndex.value].value)
}

function scrollIntoView() {
  nextTick(() => {
    const container = listRef.value
    if (!container) return
    const item = container.children[selectedIndex.value] as HTMLElement | undefined
    if (item) item.scrollIntoView({ block: 'nearest' })
  })
}

function onKeydown(event: KeyboardEvent) {
  if (!props.show) return
  switch (event.key) {
    case 'ArrowUp':
      event.preventDefault()
      moveUp()
      break
    case 'ArrowDown':
      event.preventDefault()
      moveDown()
      break
    case 'Enter':
      event.preventDefault()
      confirm()
      break
    case 'Escape':
      event.preventDefault()
      emit('close')
      break
  }
}

defineExpose({ onKeydown })
</script>

<template>
  <div
    v-if="show"
    class="fixed inset-0 z-50 flex items-start justify-center bg-black/60 pt-20"
    @click.self="emit('close')"
  >
    <div
      class="w-[28rem] overflow-hidden rounded-lg border border-gray-700 bg-gray-800 shadow-xl"
      tabindex="0"
      @keydown="onKeydown"
    >
      <!-- Title -->
      <div class="border-b border-gray-700 px-4 py-3">
        <h2 class="text-sm font-semibold text-gray-100">{{ title }}</h2>
      </div>

      <!-- Options -->
      <div ref="listRef" class="max-h-72 overflow-y-auto py-1">
        <div
          v-for="(opt, i) in options"
          :key="opt.value"
          class="flex cursor-pointer items-start gap-3 px-4 py-2"
          :class="i === selectedIndex ? 'bg-blue-600/30' : 'hover:bg-gray-700'"
          @click="emit('select', opt.value)"
          @mouseenter="selectedIndex = i"
        >
          <div class="flex-1">
            <div class="text-sm text-gray-100">{{ opt.label }}</div>
            <div v-if="opt.description" class="mt-0.5 text-xs text-gray-500">{{ opt.description }}</div>
          </div>
        </div>
        <div v-if="options.length === 0" class="px-4 py-8 text-center text-sm text-gray-500">
          No options available
        </div>
      </div>

      <!-- Footer -->
      <div class="border-t border-gray-700 px-4 py-2 text-xs text-gray-500">
        ↑↓ navigate · Enter select · Esc cancel
      </div>
    </div>
  </div>
</template>
