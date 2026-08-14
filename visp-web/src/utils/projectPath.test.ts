import { describe, it, expect } from 'vitest'
import { resolveInProject, inferKind } from './projectPath'

describe('resolveInProject', () => {
  it('case1: 相对路径保留原样', () => {
    expect(resolveInProject('/proj', 'src/main.js')).toEqual({ relPath: 'src/main.js' })
  })

  it('case2: 剥离 query 与 anchor', () => {
    expect(resolveInProject('/proj', 'src/main.js?x=1#L10')).toEqual({ relPath: 'src/main.js' })
  })

  it('case3: 项目内的绝对路径转相对', () => {
    expect(resolveInProject('/proj', '/proj/src/main.js')).toEqual({ relPath: 'src/main.js' })
  })

  it('case4: 项目外的绝对路径返回 null', () => {
    expect(resolveInProject('/proj', '/other/main.js')).toBeNull()
  })

  it('case5: .. 归一化', () => {
    expect(resolveInProject('/proj', 'src/../main.js')).toEqual({ relPath: 'main.js' })
  })

  it('case6: .. 越出项目根返回 null', () => {
    expect(resolveInProject('/proj', '../outside.js')).toBeNull()
  })

  it('case7: 空字符串与 "." 返回 null', () => {
    expect(resolveInProject('/proj', '')).toBeNull()
    expect(resolveInProject('/proj', '.')).toBeNull()
  })

  it('case8: projectPath 为 null/undefined 时返回 null', () => {
    expect(resolveInProject(null, 'src/main.js')).toBeNull()
    expect(resolveInProject(undefined, 'src/main.js')).toBeNull()
  })

  it('case9: ~/ 开头的 home 路径不在项目内', () => {
    expect(resolveInProject('/proj', '~/main.js')).toBeNull()
  })

  it('case10: 空段与 "." 段被忽略', () => {
    expect(resolveInProject('/proj', './src//main.js')).toEqual({ relPath: 'src/main.js' })
  })
})

describe('inferKind', () => {
  it('文本扩展名归为 text', () => {
    expect(inferKind('main.js')).toBe('text')
    expect(inferKind('README.md')).toBe('text')
  })

  it('图片扩展名归为 image', () => {
    expect(inferKind('logo.png')).toBe('image')
  })

  it('未知扩展名归为 other', () => {
    expect(inferKind('data.bin')).toBe('other')
  })

  it('无扩展名归为 other', () => {
    expect(inferKind('Makefile')).toBe('other')
  })
})
