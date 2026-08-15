<script setup lang="ts">
import { computed, nextTick, onMounted, watch, type Component, type ComponentPublicInstance } from 'vue'
import { useVirtualizer } from '@tanstack/vue-virtual'
import { useChatStore, type Message } from '../../stores/chat'
import { useAutoScroll } from '../../composables/useAutoScroll'
import UserMessage from './UserMessage.vue'
import AssistantMessage from './AssistantMessage.vue'
import ThinkingBlock from './ThinkingBlock.vue'
import ToolCallBlock from './ToolCallBlock.vue'
import AgentCallCard from './AgentCallCard.vue'
import StatusLine from './StatusLine.vue'
import ErrorBlock from './ErrorBlock.vue'
import ImageBlock from './ImageBlock.vue'
import UsageBadge from './UsageBadge.vue'
import StreamingText from './StreamingText.vue'
import UserQueryPanel from './UserQueryPanel.vue'

const store = useChatStore()

// tool_result is folded into its matching tool_call block (which shows the
// result inline), so it does not occupy its own row in the timeline.
const messages = computed<Message[]>(() =>
  store.messages.filter((m) => m.type !== 'tool_result'),
)

// Track thinking content changes for auto-scroll (thinking content is mutated in place)
const thinkingContentLen = computed(() =>
  store.messages
    .filter((m) => m.type === 'thinking')
    .reduce((sum, m) => sum + m.content.length, 0),
)

const { scrollContainer, scrollToBottom, onScroll, stickToBottom } = useAutoScroll([
  () => messages.value.length,
  () => store.streamingText,
  () => store.generating,
  () => thinkingContentLen.value,
  // 新用户查询出现/被回答时滚动到底（pendingQuery 在已答后置 null）
  () => store.pendingQuery,
])

const virtualizer = useVirtualizer(
  computed(() => ({
    count: messages.value.length,
    getScrollElement: () => scrollContainer.value,
    estimateSize: () => 90,
    overscan: 5,
  })),
)

function messageAt(index: number): Message {
  return messages.value[index]!
}

function componentFor(msg: Message): Component {
  switch (msg.type) {
    case 'user':
      return UserMessage
    case 'assistant':
      return AssistantMessage
    case 'thinking':
      return ThinkingBlock
    case 'tool_call':
    case 'tool_result':
      return ToolCallBlock
    case 'status':
      return StatusLine
    case 'error':
      return ErrorBlock
    case 'image':
      return ImageBlock
    case 'usage':
      return UsageBadge
    case 'user_query':
      return UserQueryPanel
  }
}

// A tool_call whose callId is bound to a subagent session renders as an
// AgentCallCard (upgraded in place once the subagent's first event arrives).
function boundSubSessionId(msg: Message): string | undefined {
  if (msg.type !== 'tool_call' || msg.callId === undefined) return undefined
  return store.agentCallBindings.get(msg.callId)
}

function measureRow(el: Element | ComponentPublicInstance | null): void {
  if (el instanceof Element) {
    virtualizer.value.measureElement(el)
  }
}

/// Find the DOM element for a virtual row by data-index, used to re-measure
/// after async content (e.g. images) loads.
function virtualRowEl(index: number): Element | null {
  return scrollContainer.value?.querySelector(`[data-index="${index}"]`) ?? null
}

function rowStyle(row: { start: number }): Record<string, string> {
  return {
    position: 'absolute',
    top: '0',
    left: '0',
    width: '100%',
    transform: `translateY(${row.start}px)`,
  }
}

onMounted(scrollTimelineToEnd)

// 虚拟列表行测量是异步的：直接设置 scrollTop 会在测量完成前停在半途。
// vue-virtual 的 scrollToIndex 会持续协调（reconcile）到目标位置直到测量
// 稳定，比手动滚动可靠；scrollToBottom 兜底虚拟列表之外的浮动内容
// （StreamingText）以及快速滚动的场景。
function scrollTimelineToEnd(): void {
  const last = messages.value.length - 1
  if (last >= 0) {
    virtualizer.value.scrollToIndex(last, { align: 'end' })
  }
  scrollToBottom()
}

// 恢复历史会话时消息被批量填充（loadHistory 清空+填充），等待渲染后
// 滚动到底；用户手动上滚时保持 stickToBottom 语义，不强制拉回。
watch(() => messages.value.length, async () => {
  await nextTick()
  if (!stickToBottom.value) return
  scrollTimelineToEnd()
})
</script>

<template>
  <div
    ref="scrollContainer"
    class="min-h-0 flex-1 overflow-y-auto"
    @scroll.passive="onScroll"
  >
    <div
      :style="{ height: `${virtualizer.getTotalSize()}px`, width: '100%', position: 'relative' }"
    >
      <div
        v-for="row in virtualizer.getVirtualItems()"
        :key="messageAt(row.index).id"
        :data-index="row.index"
        :ref="measureRow"
        :style="rowStyle(row)"
      >
        <template v-if="boundSubSessionId(messageAt(row.index))">
          <AgentCallCard :sub-session-id="boundSubSessionId(messageAt(row.index))!" />
        </template>
        <component
          v-else
          :is="componentFor(messageAt(row.index))"
          :msg="messageAt(row.index)"
          @loaded="measureRow(virtualRowEl(row.index))"
        />
      </div>
    </div>

    <!-- Streaming text renders as a special element below the virtual list -->
    <StreamingText
      v-if="store.generating || store.streamingText"
      :text="store.streamingText"
      :agent-name="store.streamingAgentName"
    />
  </div>
</template>
