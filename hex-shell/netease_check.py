#!/usr/bin/env python3
"""Compare the NetEase 叭哥说 feeds with hex-shell/netease-baseline.json.

Usage:
  python3 hex-shell/netease_check.py --changelog <changelog.json|-> --installer <installer.json|->

`-` means the download failed (the GitHub runner could not reach youdao).
Prints a Markdown summary to stdout (the workflow appends it to the step
summary). When something changed, rewrites hex-shell/netease-baseline.json
and hex-shell/netease-changelog-latest.json in place and prints
`netease_changed=1` on the last line; otherwise `netease_changed=0`.

The changelog feed is the data behind https://bug.youdao.com/#/changelog
(iau-json-store ... key=changelog); the installer feed is
https://codown.youdao.com/bageshuo/latest-windows.json.
"""

import argparse
import datetime
import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "hex-shell", "netease-baseline.json")
LATEST = os.path.join(ROOT, "hex-shell", "netease-changelog-latest.json")


def load(path):
    if not path or path == "-" or not os.path.exists(path):
        return None
    try:
        with open(path, encoding="utf-8") as handle:
            return json.load(handle)
    except Exception as error:  # noqa: BLE001 - report, never crash the job
        print(f"- 解析失败（{os.path.basename(path)}）：{type(error).__name__}: {error}")
        return None


def windows_entries(changelog):
    win = ((changelog or {}).get("data") or {}).get("platforms", {}).get("windows") or []
    win = [e for e in win if e.get("visible", True)]
    win.sort(key=lambda e: (e.get("date") or "", e.get("version") or ""), reverse=True)
    return win


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--changelog", default="-")
    parser.add_argument("--installer", default="-")
    args = parser.parse_args()

    with open(BASELINE, encoding="utf-8") as handle:
        old = json.load(handle)
    out = ["", "### 网易叭哥说"]
    changed = False

    changelog = load(args.changelog)
    new_windows = None
    if changelog is not None:
        win = windows_entries(changelog)
        top = win[0] if win else {}
        prev = (old.get("changelog") or {}).get("windows") or {}
        new_windows = {
            "latest_version": top.get("version"),
            "latest_date": top.get("date"),
            "latest_title": top.get("title"),
            "count": len(win),
        }
        log_changed = (
            prev.get("latest_version") != new_windows["latest_version"]
            or prev.get("count") != new_windows["count"]
        )
        changed = changed or log_changed
        out.append(
            "- 更新日志（bug.youdao.com/#/changelog）：Windows 最新 "
            f"{new_windows['latest_version']} · {new_windows['latest_date']} · "
            f"{new_windows['latest_title']}（共 {new_windows['count']} 条）→ "
            f"{'有新版本' if log_changed else '无变化'}"
        )
        if log_changed and top:
            for item in (top.get("changes") or [])[:8]:
                out.append(f"  - {item}")
            with open(LATEST, "w", encoding="utf-8", newline="\n") as handle:
                json.dump(
                    {
                        "fetched_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
                        "windows": win[:5],
                    },
                    handle,
                    ensure_ascii=False,
                    indent=2,
                )
                handle.write("\n")
    else:
        out.append("- 更新日志：GitHub runner 连不上 iau-json-store.youdao.com，跳过")

    installer = load(args.installer)
    new_installer = None
    if installer is not None:
        prev = old.get("installer") or {}
        new_installer = {
            "version": installer.get("version"),
            "ver": installer.get("ver"),
            "pub_date": installer.get("pub_date"),
        }
        inst_changed = (
            prev.get("version") != new_installer["version"]
            or prev.get("ver") != new_installer["ver"]
        )
        changed = changed or inst_changed
        notes = str(installer.get("notes") or "").strip().replace("\n", " / ")[:400]
        out.append(
            f"- 安装包（latest-windows.json）：{new_installer['version']} "
            f"(ver {new_installer['ver']}, {new_installer['pub_date']}) → "
            f"{'有新版本' if inst_changed else '无变化'}"
        )
        out.append(f"  - 说明：{notes}")
        if inst_changed:
            old.setdefault("installer", {}).update(
                {**new_installer, "notes": notes, "source": "https://codown.youdao.com/bageshuo/latest-windows.json"}
            )
    else:
        out.append("- 安装包：GitHub runner 连不上 codown.youdao.com，跳过")

    if new_windows is not None and changed:
        old.setdefault("changelog", {}).setdefault("windows", {}).update(new_windows)
    if changed:
        with open(BASELINE, "w", encoding="utf-8", newline="\n") as handle:
            json.dump(old, handle, ensure_ascii=False, indent=2)
            handle.write("\n")

    print("\n".join(out))
    print(f"netease_changed={1 if changed else 0}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
