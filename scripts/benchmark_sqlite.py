#!/usr/bin/env python3
"""Create a realistic 10k+ row SQLite dataset and benchmark core cockpit queries."""
from __future__ import annotations

import json
import random
import sqlite3
import statistics
import string
import tempfile
import time
import uuid
from datetime import date, datetime, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MIGRATIONS = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
REPORT_DIR = ROOT / "docs" / "reports"
OUT_JSON = REPORT_DIR / "benchmark-results.json"
OUT_MD = REPORT_DIR / "PERFORMANCE_REPORT.md"
RNG = random.Random(20260803)


def uid() -> str:
    return str(uuid.uuid4())


def percentile(values: list[float], p: float) -> float:
    values = sorted(values)
    if not values:
        return 0.0
    index = min(len(values) - 1, max(0, round((len(values) - 1) * p)))
    return values[index]


def bench(connection: sqlite3.Connection, name: str, sql: str, params: tuple, runs: int = 120) -> dict:
    connection.execute(sql, params).fetchall()
    timings: list[float] = []
    for _ in range(runs):
        start = time.perf_counter_ns()
        connection.execute(sql, params).fetchall()
        timings.append((time.perf_counter_ns() - start) / 1_000_000)
    return {
        "name": name,
        "runs": runs,
        "p50_ms": round(percentile(timings, 0.50), 3),
        "p95_ms": round(percentile(timings, 0.95), 3),
        "max_ms": round(max(timings), 3),
        "mean_ms": round(statistics.mean(timings), 3),
    }


def seed(connection: sqlite3.Connection) -> dict[str, int]:
    today = date.today()
    project_ids = [uid() for _ in range(120)]
    stage_ids: list[list[str]] = []
    projects = []
    stages = []
    for i, project_id in enumerate(project_ids):
        status = "active" if i < 95 else ("completed" if i < 112 else "paused")
        planned = (today + timedelta(days=(i % 180) - 20)).isoformat()
        projects.append((project_id, f"科研项目 {i:03d} 传感器与算法", "验证研究路线", f"项目 {i} 的详细说明", status, 1 + i % 5, i % 17 == 0, today.isoformat(), planned, 0.0, 0))
        ids = []
        for position, stage_name in enumerate(["研究问题与目标", "文献综述", "方案设计", "实验准备", "数据采集", "数据处理", "模型与方法", "结果分析", "论文写作", "投稿与返修"]):
            stage_id = uid()
            ids.append(stage_id)
            stages.append((stage_id, project_id, stage_name, 10.0, position, 0.0))
        stage_ids.append(ids)
    connection.executemany(
        "INSERT INTO projects(id,name,goal,description,status,priority,pinned,start_date,planned_end_date,progress,blocked_count) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        projects,
    )
    connection.executemany("INSERT INTO project_stages(id,project_id,name,weight,position,progress) VALUES(?,?,?,?,?,?)", stages)
    connection.executemany("UPDATE projects SET current_stage_id=? WHERE id=?", [(stage_ids[i][0], project_ids[i]) for i in range(len(project_ids))])

    task_rows = []
    task_ids = []
    statuses = ["not_started", "in_progress", "waiting", "blocked", "completed"]
    importances = ["low", "normal", "normal", "high", "critical"]
    for i in range(10_000):
        project_index = i % len(project_ids)
        task_id = uid()
        task_ids.append(task_id)
        status = statuses[i % len(statuses)]
        due = None if i % 7 == 0 else (datetime.now() + timedelta(days=(i % 120) - 25, hours=i % 24)).strftime("%Y-%m-%dT%H:%M:%S")
        progress = 100.0 if status == "completed" else float((i * 7) % 90)
        task_rows.append((task_id, project_ids[project_index], None, stage_ids[project_index][i % 10], f"任务 {i:05d} 数据处理与模型验证", "任务说明", status, importances[i % 5], due, 30 + (i % 360), 1.0 + (i % 4) * 0.25, progress, int(i < 3), today.isoformat() if i < 3 else None))
    connection.executemany(
        "INSERT INTO tasks(id,project_id,parent_id,stage_id,title,description,status,importance,due_at,estimated_minutes,weight,progress,is_focus,focus_date) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        task_rows,
    )
    dependencies = [(task_ids[i], task_ids[i - 1]) for i in range(1, len(task_ids), 9)]
    connection.executemany("INSERT INTO task_dependencies(task_id,depends_on_task_id) VALUES(?,?)", dependencies)

    experiments = []
    for i in range(2_400):
        experiments.append((uid(), project_ids[i % len(project_ids)], f"实验 {i:04d}", "completed" if i % 3 else "in_progress", (today - timedelta(days=i % 700)).isoformat(), "实验结果摘要", "[]"))
    connection.executemany("INSERT INTO experiments(id,project_id,title,status,experiment_date,summary,content_json) VALUES(?,?,?,?,?,?,?)", experiments)

    literature = []
    for i in range(2_000):
        literature.append((uid(), f"Flexible Sensor and Deep Learning Study {i:04d}", f"Author{i % 80}", 2017 + i % 10, "read" if i % 2 else "unread", f"C:/papers/{i:04d}.pdf"))
    connection.executemany("INSERT INTO literature(id,title,first_author,year,reading_status,file_path) VALUES(?,?,?,?,?,?)", literature)

    cards = [(uid(), f"知识卡片 {i:04d}", "核心摘要", "知识正文", literature[i % len(literature)][0]) for i in range(3_000)]
    connection.executemany("INSERT INTO knowledge_cards(id,title,summary,content,source_literature_id) VALUES(?,?,?,?,?)", cards)

    files = []
    for i in range(4_000):
        project_id = project_ids[i % len(project_ids)]
        category = ["literature", "experiment_data", "code_models", "figures", "manuscripts"][i % 5]
        name = f"research-file-{i:05d}.dat"
        files.append((uid(), project_id, category, name, f"projects/{project_id}/{category}/{name}", "dat", 1024 + i, f"hash{i:05d}"))
    connection.executemany("INSERT INTO managed_files(id,project_id,category,display_name,relative_path,extension,size_bytes,current_hash) VALUES(?,?,?,?,?,?,?,?)", files)

    todos = [(uid(), f"待办事项 {i:04d}", int(i < 5), 0) for i in range(1_560)]
    connection.executemany("INSERT INTO todos(id,title,pinned,completed) VALUES(?,?,?,?)", todos)

    events = [(uid(), f"日程 {i:03d}", "research", f"{today.isoformat()}T{8 + i % 12:02d}:00:00", None, "实验室", "") for i in range(80)]
    connection.executemany("INSERT INTO calendar_events(id,title,event_type,start_at,end_at,location,notes) VALUES(?,?,?,?,?,?,?)", events)

    connection.commit()
    return {
        "projects": len(projects),
        "stages": len(stages),
        "tasks": len(task_rows),
        "dependencies": len(dependencies),
        "experiments": len(experiments),
        "literature": len(literature),
        "knowledge_cards": len(cards),
        "managed_files": len(files),
        "todos": len(todos),
        "calendar_events": len(events),
    }


def main() -> None:
    REPORT_DIR.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="g-research-benchmark-") as tmp:
        db_path = Path(tmp) / "benchmark.db"
        connection = sqlite3.connect(db_path)
        connection.execute("PRAGMA journal_mode=WAL")
        connection.execute("PRAGMA synchronous=NORMAL")
        connection.execute("PRAGMA cache_size=-20000")
        for migration in MIGRATIONS:
            connection.executescript(migration.read_text(encoding="utf-8"))
        counts = seed(connection)
        project_id = connection.execute("SELECT id FROM projects WHERE status='active' LIMIT 1").fetchone()[0]
        today = date.today().isoformat()

        results = [
            bench(connection, "项目列表（筛选与排序）", """
                SELECT p.id,p.name,p.status,
                  (SELECT name FROM project_stages s WHERE s.id=p.current_stage_id),
                  p.progress,p.planned_end_date,
                  (SELECT MIN(due_at) FROM tasks t WHERE t.project_id=p.id AND t.status NOT IN ('completed','cancelled') AND due_at IS NOT NULL),
                  p.blocked_count,p.priority,p.pinned,p.description,p.updated_at
                FROM projects p
                WHERE (?='' OR p.status=?)
                ORDER BY p.pinned DESC,p.blocked_count DESC,
                  CASE WHEN p.planned_end_date IS NULL THEN 1 ELSE 0 END,p.planned_end_date,p.priority DESC
                LIMIT 24 OFFSET 48
            """, ("active", "active")),
            bench(connection, "单项目任务页（200 条分页）", """
                SELECT t.id,t.title,t.status,t.importance,t.due_at,s.name,
                  EXISTS(SELECT 1 FROM task_dependencies d JOIN tasks p ON p.id=d.depends_on_task_id WHERE d.task_id=t.id AND p.status NOT IN ('completed','cancelled'))
                FROM tasks t LEFT JOIN project_stages s ON s.id=t.stage_id
                WHERE t.project_id=?
                ORDER BY CASE t.status WHEN 'blocked' THEN 0 WHEN 'in_progress' THEN 1 ELSE 2 END,
                  CASE WHEN t.due_at IS NULL THEN 1 ELSE 0 END,t.due_at
                LIMIT 200
            """, (project_id,)),
            bench(connection, "首页今日三件事", """
                SELECT id,title,status,importance,due_at FROM tasks
                WHERE status NOT IN ('completed','cancelled')
                ORDER BY CASE status WHEN 'blocked' THEN 0 WHEN 'in_progress' THEN 1 ELSE 2 END,
                  CASE importance WHEN 'critical' THEN 0 WHEN 'high' THEN 1 ELSE 2 END,
                  CASE WHEN due_at IS NULL THEN 1 ELSE 0 END,due_at
                LIMIT 3
            """, ()),
            bench(connection, "文献列表（最近导入）", """
                SELECT id,title,first_author,year,reading_status,imported_at
                FROM literature WHERE reading_status=? ORDER BY imported_at DESC LIMIT 100
            """, ("unread",)),
            bench(connection, "项目文件列表", """
                SELECT id,display_name,extension,size_bytes,version_count,modified_at
                FROM managed_files WHERE project_id=? AND category=?
                ORDER BY modified_at DESC,display_name LIMIT 200
            """, (project_id, "literature")),
            bench(connection, "全局 FTS5 搜索", """
                SELECT entity_type,entity_id,title,subtitle,bm25(global_search)
                FROM global_search WHERE global_search MATCH ?
                ORDER BY bm25(global_search) LIMIT 12
            """, ('"research"*',)),
            bench(connection, "首页 Todo", """
                SELECT id,title,pinned,completed_at FROM todos
                WHERE completed=0
                ORDER BY pinned DESC,created_at LIMIT 100
            """, ()),
        ]

        plans = {}
        plan_queries = {
            "tasks": ("SELECT id FROM tasks WHERE project_id=? AND status=? ORDER BY due_at LIMIT 100", (project_id, "in_progress")),
            "files": ("SELECT id FROM managed_files WHERE project_id=? AND category=? ORDER BY modified_at DESC LIMIT 100", (project_id, "literature")),
            "literature": ("SELECT id FROM literature WHERE reading_status=? ORDER BY imported_at DESC LIMIT 100", ("unread",)),
        }
        for name, (sql, params) in plan_queries.items():
            plans[name] = [row[3] for row in connection.execute("EXPLAIN QUERY PLAN " + sql, params).fetchall()]

        payload = {
            "generated_at": datetime.now().isoformat(timespec="seconds"),
            "database_size_mb": round(db_path.stat().st_size / 1024 / 1024, 2),
            "row_counts": counts,
            "benchmarks": results,
            "query_plans": plans,
            "target": "核心列表与聚合查询 P95 < 150 ms on 10,000 tasks",
            "passed": all(item["p95_ms"] < 150 for item in results),
        }
        OUT_JSON.write_text(json.dumps(payload, ensure_ascii=False, indent=2), encoding="utf-8")
        lines = [
            "# G Research Cockpit 10,000+ 数据性能报告",
            "",
            f"- 生成时间：{payload['generated_at']}",
            f"- 临时数据库大小：{payload['database_size_mb']} MB",
            f"- 性能目标：{payload['target']}",
            f"- 结果：{'通过' if payload['passed'] else '未通过'}",
            "",
            "## 数据规模",
            "",
            "| 数据表 | 数量 |",
            "|---|---:|",
        ]
        lines.extend(f"| {key} | {value:,} |" for key, value in counts.items())
        lines += ["", "## 查询结果", "", "| 场景 | P50 | P95 | 最大值 |", "|---|---:|---:|---:|"]
        lines.extend(f"| {r['name']} | {r['p50_ms']:.3f} ms | {r['p95_ms']:.3f} ms | {r['max_ms']:.3f} ms |" for r in results)
        lines += ["", "## 查询计划", ""]
        for name, plan in plans.items():
            lines.append(f"### {name}")
            lines.append("")
            lines.append("```text")
            lines.extend(plan)
            lines.append("```")
            lines.append("")
        OUT_MD.write_text("\n".join(lines), encoding="utf-8")
        print(json.dumps(payload, ensure_ascii=False, indent=2))
        connection.close()


if __name__ == "__main__":
    main()
