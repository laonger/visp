import { fetchProjectFiles } from '../api/client'

// '2026-08-15-pong-design.md' → topic 'pong'；topic 可含连字符
const DESIGN_FILENAME = /^(\d{4}-\d{2}-\d{2})-(.+)-design\.md$/i

export function extractTopicFromDesignFilename(name: string): string | null {
  const m = DESIGN_FILENAME.exec(name)
  return m ? m[2]! : null
}

export function extractTitleFromMarkdown(text: string): string | null {
  const heading = text
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line.startsWith('# '))
  return heading ? heading.slice(2).trim() : null
}

// 引导词：称呼/请求前缀 + 动作动词（长词在前，交替匹配需贪婪）
const LEADING_NOISE =
  /^(请|麻烦|帮我|帮帮忙|帮忙|求求|求|我想|我想要|能否|可以)?\s*(做一个|做一下|做个|做|制作|写一个|写个|写|开发一个|开发|实现一个|实现|创建一个|创建|搞一个|搞个|搞|整一个|整个|来一个|来|设计一个|设计)?[\s，,。！!？?：:;；]*/

export function refineGameNameFromPrompt(prompt: string): string {
  const trimmed = prompt.trim()
  const stripped = trimmed.replace(LEADING_NOISE, '').trim()
  return stripped || trimmed
}

/// 按优先级推断游戏名：design 文件名 → TODO.md 标题 → 用户需求提炼 → basename
///
/// 先用 files 端点列根目录确认目录/文件存在，只请求存在的路径，
/// 避免对不存在的文件发请求产生 404 资源加载错误。
export async function inferGameName(
  sessionId: string,
  projectPath: string,
  lastUserMessage: string,
): Promise<string> {
  try {
    const root = await fetchProjectFiles(sessionId)

    // 1. docs/design 下最新设计文档（文件名含日期前缀，字典序降序即时间降序）
    if (root.entries.some((e) => e.name === 'docs' && e.kind === 'dir')) {
      try {
        const design = await fetchProjectFiles(sessionId, 'docs/design')
        const newestTopic = [...design.entries]
          .sort((a, b) => b.name.localeCompare(a.name))
          .map((e) => extractTopicFromDesignFilename(e.name))
          .find((t): t is string => t !== null)
        if (newestTopic) return newestTopic
      } catch {
        // 目录不存在/读取失败 → 下一级
      }
    }

    // 2. TODO.md 首行标题（daemon files 端点返回文件内容时）
    if (root.entries.some((e) => e.name === 'TODO.md')) {
      try {
        const todo = await fetchProjectFiles(sessionId, 'TODO.md')
        const content = (todo as { content?: string }).content
        const title = content ? extractTitleFromMarkdown(content) : null
        if (title) return title
      } catch {
        // 文件不可读 → 下一级
      }
    }
  } catch {
    // 根目录不可读 → 直接走 3/4
  }

  // 3. 用户最后一条需求提炼
  const refined = refineGameNameFromPrompt(lastUserMessage)
  if (refined) return refined

  // 4. 兜底：project_path basename（现状行为）
  return projectPath.split(/[\\/]/).filter(Boolean).pop() ?? ''
}
