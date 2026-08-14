import type { ProjectFileKind } from '../api/types'

const TEXT_EXTS = new Set(['js', 'mjs', 'html', 'htm', 'md', 'markdown', 'css', 'json', 'txt'])
const IMAGE_EXTS = new Set(['png', 'jpg', 'jpeg', 'gif', 'svg', 'webp'])

function extOf(name: string): string | null {
  const m = /\.([^./]+)$/.exec(name)
  return m ? m[1] : null
}

// 剥离 query/anchor 并归一化相对路径；越出项目根返回 null
export function resolveInProject(
  projectPath: string | null | undefined,
  raw: string,
): { relPath: string } | null {
  if (!projectPath) return null

  const cleaned = raw.split('?')[0].split('#')[0]
  if (cleaned === '' || cleaned.startsWith('~/')) return null

  let rel: string
  if (cleaned.startsWith('/')) {
    // 绝对路径：必须在项目根内（裸项目根视为空路径 → 不可用）
    if (cleaned === projectPath) return null
    if (!cleaned.startsWith(projectPath + '/')) return null
    rel = cleaned.slice(projectPath.length + 1)
  } else {
    rel = cleaned
  }

  const stack: string[] = []
  for (const seg of rel.split('/')) {
    if (seg === '' || seg === '.') continue
    if (seg === '..') {
      if (stack.length === 0) return null
      stack.pop()
      continue
    }
    stack.push(seg)
  }
  if (stack.length === 0) return null
  return { relPath: stack.join('/') }
}

// 前端扩展名 → kind 分类（与后端 browse classify_kind 对齐；无扩展名/未知 → other）
export function inferKind(name: string): ProjectFileKind {
  const ext = extOf(name)
  if (ext && TEXT_EXTS.has(ext)) return 'text'
  if (ext && IMAGE_EXTS.has(ext)) return 'image'
  return 'other'
}
