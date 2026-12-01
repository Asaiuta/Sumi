"""Supervise inactive, no-activate, or explicitly foreground GUI acceptance."""

import argparse
import json
import math
import msvcrt
import os
from pathlib import Path
import subprocess
import sys
import time

import psutil
import win32api
import win32con
import win32event
import win32job
import win32process

import windows


def members(job):
    return list(win32job.QueryInformationJobObject(job, win32job.JobObjectBasicProcessIdList))


def launch(command, name, env, job, log):
    startup = win32process.STARTUPINFO()
    if name:
        startup.lpDesktop = f"WinSta0\\{name}"
    startup.dwFlags = win32con.STARTF_USESTDHANDLES
    with open(os.devnull, "rb") as source:
        startup.hStdInput = msvcrt.get_osfhandle(source.fileno())
        startup.hStdOutput = startup.hStdError = msvcrt.get_osfhandle(log.fileno())
        os.set_handle_inheritable(startup.hStdInput, True)
        os.set_handle_inheritable(startup.hStdOutput, True)
        flags = win32con.CREATE_SUSPENDED | subprocess.CREATE_NO_WINDOW | win32con.CREATE_UNICODE_ENVIRONMENT
        try:
            process, thread, pid, _ = win32process.CreateProcess(
                None, subprocess.list2cmdline(command), None, None, True, flags, env, None, startup
            )
        finally:
            os.set_handle_inheritable(startup.hStdOutput, False)
    try:
        win32job.AssignProcessToJobObject(job, process)
        win32process.ResumeThread(thread)
    except BaseException:
        win32api.TerminateProcess(process, 1)
        win32event.WaitForSingleObject(process, 5000)
        process.Close()
        raise
    finally:
        thread.Close()
    return process, pid


def observe(receipt, job, started):
    foreground = windows.foreground_owner()
    monitor = receipt["foreground_monitor"]
    previous = monitor["last"] or receipt["launch_foreground"]
    monitor["check_count"] += 1
    monitor["first"] = monitor["first"] or foreground
    monitor["last"] = foreground
    if foreground != previous:
        if len(monitor["changes"]) < 64:
            monitor["changes"].append(
                dict(before=previous, after=foreground, elapsed=time.monotonic() - started)
            )
        else:
            monitor["dropped_changes"] += 1
    input_name = windows.active_input_desktop_name()
    receipt["input_desktop_last"] = input_name
    if receipt["desktop"] and input_name.casefold() == receipt["desktop"].casefold():
        receipt["switched_to_desktop"] = True
        raise RuntimeError("acceptance desktop became the input desktop")
    if receipt.get("mode") == "foreground":
        if input_name != receipt["input_desktop_before"]:
            raise RuntimeError("input desktop changed during foreground acceptance")
        return
    if foreground["pid"] in members(job):
        try:
            process_name = psutil.Process(foreground["pid"]).name()
        except psutil.Error:
            process_name = None
        receipt["foreground_violation"] = dict(
            **foreground,
            process_name=process_name,
            thread_desktop=windows.thread_desktop(foreground["thread"]),
            input_desktop=input_name,
            elapsed=time.monotonic() - started,
        )
        raise RuntimeError("owned process became foreground on the user desktop")


def run(command, path, timeout, background=False, foreground=False):
    if background and foreground:
        raise ValueError("background and foreground modes are mutually exclusive")
    path.parent.mkdir(parents=True, exist_ok=True)
    receipt = dict(
        status="starting",
        mode="foreground" if foreground else "background" if background else "isolated",
        command=command,
        switched_to_desktop=False,
        exit_code=None,
        foreground_monitor=dict(check_count=0, first=None, last=None, changes=[], dropped_changes=0),
        remaining_descendants=[],
        error=None,
    )
    with path.open("x", encoding="utf-8") as output:
        json.dump(receipt, output)
    started = time.monotonic()
    process = desktop = job = None
    try:
        name, desktop = (None, None) if background or foreground else windows.create_isolated_desktop()
        receipt.update(
            desktop=name,
            launch_foreground=windows.foreground_owner(),
            input_desktop_before=windows.active_input_desktop_name(),
        )
        job = win32job.CreateJobObject(None, "")
        info = win32job.QueryInformationJobObject(job, win32job.JobObjectExtendedLimitInformation)
        info["BasicLimitInformation"]["LimitFlags"] = win32job.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        win32job.SetInformationJobObject(job, win32job.JobObjectExtendedLimitInformation, info)
        env = dict(os.environ, CODEX_ACCEPTANCE_RECEIPT=str(path.resolve()))
        env.pop("CODEX_ACCEPTANCE_DESKTOP", None)
        env.pop("CODEX_ACCEPTANCE_BACKGROUND", None)
        env.pop("CODEX_ACCEPTANCE_FOREGROUND", None)
        if foreground:
            env["CODEX_ACCEPTANCE_FOREGROUND"] = "1"
        elif background:
            env["CODEX_ACCEPTANCE_BACKGROUND"] = "1"
        else:
            env["CODEX_ACCEPTANCE_DESKTOP"] = name
        log_path = path.with_name(path.name + ".log")
        with log_path.open("xb") as log:
            process, receipt["pid"] = launch(command, name, env, job, log)
        while True:
            observe(receipt, job, started)
            if win32event.WaitForSingleObject(process, 100) == win32event.WAIT_OBJECT_0:
                break
            if time.monotonic() - started >= timeout:
                raise TimeoutError(f"collector exceeded {timeout:g} seconds")
        observe(receipt, job, started)
        receipt["exit_code"] = win32process.GetExitCodeProcess(process)
        if receipt["exit_code"]:
            raise RuntimeError(f"collector exited {receipt['exit_code']}; see {log_path}")
        drain_until = time.monotonic() + 2
        while members(job):
            observe(receipt, job, started)
            if time.monotonic() >= drain_until:
                raise RuntimeError("collector exited with live descendants")
            time.sleep(0.05)
        receipt["status"] = "completed"
    except Exception as error:
        receipt.update(status="failed", error=f"{type(error).__name__}: {error}")
    finally:
        try:
            if job is not None:
                remaining = members(job)
                if remaining:
                    receipt["terminated_pids"] = remaining
                    win32job.TerminateJobObject(job, 1)
                    deadline = time.monotonic() + 5
                    while time.monotonic() < deadline and (
                        members(job) or any(psutil.pid_exists(pid) for pid in remaining)
                    ):
                        time.sleep(0.02)
                receipt["remaining_descendants"] = sorted(
                    set(members(job)) | {pid for pid in remaining if psutil.pid_exists(pid)}
                )
            if process is not None:
                receipt["exit_code"] = win32process.GetExitCodeProcess(process)
            receipt.update(
                foreground_after=windows.foreground_owner(),
                input_desktop_after=windows.active_input_desktop_name(),
            )
        except Exception as error:
            receipt.update(status="failed", error=f"cleanup: {error}")
        finally:
            if process is not None:
                process.Close()
            if job is not None:
                job.Close()
            if desktop is not None:
                windows.user.CloseDesktop(desktop)
            temporary = path.with_name(path.name + ".tmp")
            temporary.write_text(json.dumps(receipt, ensure_ascii=False, indent=2), encoding="utf-8")
            temporary.replace(path)
    if receipt["error"]:
        print(receipt["error"], file=sys.stderr)
    return 0 if receipt["status"] == "completed" else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=1800)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--background", action="store_true", help="Monitor a no-activate collector on the session desktop"
    )
    mode.add_argument(
        "--foreground", action="store_true", help="Allow owned foreground windows for interactive acceptance"
    )
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command or not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("provide a positive finite timeout and a command after --")
    return run(command, args.receipt, args.timeout, args.background, args.foreground)


if __name__ == "__main__":
    raise SystemExit(main())
