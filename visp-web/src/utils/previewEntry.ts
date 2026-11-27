import { fetchProjectFiles } from '../api/client'
import type { ProjectFilesResult } from '../api/types'

type ListProjectFiles = (sessionId: string, path?: string) => Promise<ProjectFilesResult>

function normalizePath(path: string): string {
  return path.replace(/\\/g, '/')
}

/** Locate a game entry point when the session root contains a nested game directory. */
export async function resolvePreviewEntry(
  sessionId: string,
  listFiles: ListProjectFiles = fetchProjectFiles,
): Promise<string> {
  try {
    const root = await listFiles(sessionId)
    const rootIndex = root.entries.find(
      (entry) => entry.kind === 'text' && entry.name.toLowerCase() === 'index.html',
    )
    if (rootIndex) return normalizePath(rootIndex.path)

    const directories = root.entries.filter((entry) => entry.kind === 'dir').slice(0, 40)
    const listings = await Promise.allSettled(
      directories.map((entry) => listFiles(sessionId, entry.path)),
    )

    const candidates: Array<{ path: string; hasTodo: boolean }> = []
    for (const listing of listings) {
      if (listing.status !== 'fulfilled') continue
      const index = listing.value.entries.find(
        (entry) => entry.kind === 'text' && entry.name.toLowerCase() === 'index.html',
      )
      if (!index) continue
      candidates.push({
        path: normalizePath(index.path),
        hasTodo: listing.value.entries.some((entry) => entry.name.toLowerCase() === 'todo.md'),
      })
    }

    candidates.sort((a, b) => Number(b.hasTodo) - Number(a.hasTodo) || a.path.localeCompare(b.path))
    return candidates[0]?.path ?? 'index.html'
  } catch {
    return 'index.html'
  }
}

export function encodePreviewPath(path: string): string {
  return normalizePath(path)
    .split('/')
    .filter(Boolean)
    .map(encodeURIComponent)
    .join('/')
}
