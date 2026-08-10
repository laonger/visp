<script setup lang="ts">
import { computed, ref, watch, nextTick } from 'vue'
import { filterCommands, type SlashCommand } from '../../utils/commands'

const props = defineProps<{
  show: boolean
  input: string
}>()

const emit = defineEmits<{
  (e: 'select', command: SlashCommand): void
  (e: 'close'): void
}>()

const selectedIndex = ref(0)
const listRef = ref<HTMLDivElement | null>(null)

const commands = computed(() => filterCommands(props.input))

watch(() => props.input, () => {
  selectedIndex.value = 0
})

watch(commands, () => {
  selectedIndex.value = 0
})

function moveUp() {
  if (commands.value.length === 0) return
  selectedIndex.value = selectedIndex.value > 0
    ? selectedIndex.value - 1
    : commands.value.length - 1
  scrollIntoView()
}

function moveDown() {
  if (commands.value.length === 0) return
  selectedIndex.value = selectedIndex.value < commands.value.length - 1
    ? selectedIndex.value + 1
    : 0
  scrollIntoView()
}

function confirm() {
  if (commands.value.length === 0) return
  emit('select', commands.value[selectedIndex.value])
}

function scrollIntoView() {
  nextTick(() => {
    const container = listRef.value
    if (!container) return
    const item = container.children[selectedIndex.value] as HTMLElement | undefined
    if (item) {
      item.scrollIntoView({ block: 'nearest' })
    }
  })
}

defineExpose({ moveUp, moveDown, confirm, selectedIndex })
</script>

<template>
  <div
    v-if="show && commands.length > 0"
    class="absolute bottom-full left-0 mb-2 w-96 rounded-lg border border-gray-700 bg-gray-800 shadow-xl"
  >
    <div ref="listRef" class="max-h-64 overflow-y-auto py-1">
      <div
        v-for="(cmd, i) in commands"
        :key="cmd.name"
        class="flex cursor-pointer items-start gap-3 px-3 py-2"
        :class="i === selectedIndex ? 'bg-blue-600/30' : 'hover:bg-gray-700'"
        @click="emit('select', cmd)"
        @mouseenter="selectedIndex = i"
      >
        <div class="flex-1">
          <div class="flex items-center gap-2">
            <span class="text-sm font-medium text-gray-100">{{ cmd.name }}</span>
            <span
              class="rounded px-1.5 py-0.5 text-[10px] font-medium"
              :class="cmd.handler === 'local' ? 'bg-gray-600 text-gray-300' : 'bg-blue-900 text-blue-300'"
            >
              {{ cmd.handler === 'local' ? 'local' : 'daemon' }}
            </span>
          </div>
          <div class="mt-0.5 text-xs text-gray-400">{{ cmd.description }}</div>
          <div class="mt-0.5 text-xs text-gray-600">{{ cmd.usage }}</div>
        </div>
      </div>
    </div>
  </div>
</template>
