#!/usr/bin/env python3
"""visp OTel trace CSV 分析脚本（可复用）

用法:
    python3 analyze_trace.py <csv路径> [--json]

功能:
    - 解析 metrics.session.summary 行（15 个 session 级汇总）
    - 输出时间线、token 统计、异常检测
    - 支持多文件对比（传入多个 CSV 时输出对比表）

已知问题:
    - Langfuse 导出的 CSV 存在列错位（每行 76 列 vs 表头 75 列，
      langfuse.trace.tags 含逗号导致 [28]-[34] 串位，[72]-[75] 串位）
    - 核心数值字段 [0]-[27]（时间、duration、tokens、session id）已验证可靠
    - 本脚本只依赖可靠字段；visp.subagent.session_id 列实际为 agent 类型名

可靠字段索引（0-based）:
    10 event_duration_ns      12 event_llm_calls
    15 event_session.id       17 event_time_unix_nano_epoch
    19 event_tool_calls       20 event_tool_duration_ms
    21 event_total_tokens_input   22 event_total_tokens_output
    26 langfuse.session.id    74 visp.subagent.session_id(实为 agent 类型)
"""
import csv
import json
import sys
from collections import Counter
from datetime import datetime, timezone

# 可靠字段名（表头索引已人工验证）
KEY_FIELDS = [
    "event_name", "event_session.id", "event_time_unix_nano_epoch",
    "event_duration_ns", "event_llm_calls", "event_tool_calls",
    "event_tool_duration_ms", "event_total_tokens_input",
    "event_total_tokens_output", "event_cache_read_tokens",
    "event_cache_creation_tokens", "visp.subagent.session_id",
    "langfuse.session.id",
]

def to_int(v):
    try:
        return int(v)
    except (TypeError, ValueError):
        return 0

def parse(path):
    with open(path, newline="", encoding="utf-8") as f:
        rows = list(csv.DictReader(f))
    summaries = [r for r in rows if r.get("event_name") == "metrics.session.summary"]
    sessions = []
    for r in summaries:
        end = to_int(r.get("event_time_unix_nano_epoch"))
        dur = to_int(r.get("event_duration_ns")) / 1e9
        sessions.append({
            "agent": r.get("visp.subagent.session_id") or "MAIN",
            "sid": (r.get("event_session.id") or "")[:8],
            "start": end - dur * 1e9,
            "end": end,
            "dur": dur,
            "llm": to_int(r.get("event_llm_calls")),
            "tool": to_int(r.get("event_tool_calls")),
            "tms": to_int(r.get("event_tool_duration_ms")),
            "tin": to_int(r.get("event_total_tokens_input")),
            "tout": to_int(r.get("event_total_tokens_output")),
            "cache": to_int(r.get("event_cache_read_tokens")),
        })
    sessions.sort(key=lambda s: s["start"])
    return sessions, rows

def fmt_time(ts):
    return datetime.fromtimestamp(ts / 1e9, tz=timezone.utc).strftime("%H:%M:%S")

def report(path):
    sessions, rows = parse(path)
    if not sessions:
        print(f"[{path}] 无 metrics.session.summary 行")
        return None

    print(f"\n=== {path} ===")
    print(f"总行数: {len(rows)} | session 数: {len(sessions)}")
    print(f"{'类型':6s} {'sid':8s} {'起':8s} {'止':8s} {'耗时':>7s} {'LLM':>3s} {'工具':>3s} {'工具ms':>7s} {'输入':>9s} {'输出':>7s} {'cache':>7s}")
    for s in sessions:
        print(f"{s['agent']:6s} {s['sid']} {fmt_time(s['start'])} {fmt_time(s['end'])} "
              f"{s['dur']:7.1f} {s['llm']:3d} {s['tool']:3d} {s['tms']:7d} "
              f"{s['tin']:9,d} {s['tout']:7,d} {s['cache']:7,d}")

    tin = sum(s["tin"] for s in sessions)
    tout = sum(s["tout"] for s in sessions)
    cache = sum(s["cache"] for s in sessions)
    wall = (sessions[-1]["end"] - sessions[0]["start"]) / 1e9 if len(sessions) > 1 else sessions[0]["dur"]
    print(f"\n墙钟总耗时: {wall:.0f}s ({wall/60:.1f}min)")
    print(f"总输入: {tin:,} | 总输出: {tout:,} | 输入:输出 = {tin/max(tout,1):.1f}:1 | cache_read: {cache:,}")

    # 异常检测：工具耗时 > 1s 的 session
    heavy = [s for s in sessions if s["tms"] > 1000]
    if heavy:
        print(f"\n⚠ 工具耗时异常(>1s):")
        for s in heavy:
            print(f"  {s['agent']} {s['sid']} 工具耗时 {s['tms']/1000:.1f}s, LLM {s['llm']} 次, 输入 {s['tin']:,}")
    big = [s for s in sessions if s["tin"] > max(tin / max(len(sessions), 1), 300_000)]
    if big:
        print(f"⚠ 输入占比异常:")
        for s in big:
            print(f"  {s['agent']} {s['sid']} 输入 {s['tin']:,} ({s['tin']/max(tin,1)*100:.1f}%)")
    if cache == 0 and tin > 100_000:
        print(f"⚠ cache_read 全为 0（OpenAI 兼容路径未启用 prompt caching，见 2026-09-01 分析 §4.2）")

    return {"path": path, "wall": wall, "tin": tin, "tout": tout, "cache": cache,
            "llm": sum(s["llm"] for s in sessions), "sessions": len(sessions)}

def main():
    paths = sys.argv[1:]
    if not paths:
        print(__doc__)
        sys.exit(1)
    results = [report(p) for p in paths if p != "--json"]
    results = [r for r in results if r]
    if "--json" in sys.argv and results:
        print(json.dumps(results, indent=2, ensure_ascii=False))
    if len(results) > 1:
        print("\n=== 多文件对比 ===")
        print(f"{'文件':40s} {'墙钟s':>7s} {'session':>7s} {'LLM':>5s} {'输入':>10s} {'输出':>8s} {'cache':>8s}")
        for r in results:
            print(f"{r['path']:40s} {r['wall']:7.0f} {r['sessions']:7d} {r['llm']:5d} "
                  f"{r['tin']:10,d} {r['tout']:8,d} {r['cache']:8,d}")

if __name__ == "__main__":
    main()