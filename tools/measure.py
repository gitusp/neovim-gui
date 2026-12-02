#!/usr/bin/env python3
"""Measures what docs/decisions.md records about nvim in D3, D6, D9, D36, and D41.

    python3 tools/measure.py first-flush   # D3: from nvim_ui_attach to the first flush
    python3 tools/measure.py mode-change   # D6: from nvim_input to its mode_change
    python3 tools/measure.py macism        # D6: starting macism, next to starting /usr/bin/true
    python3 tools/measure.py terminal      # D9: :terminal /usr/bin/seq 1 3000000 at three scrollback values
    python3 tools/measure.py discard-flush # D36: from the message that turns the route raw to the next flush
    python3 tools/measure.py open          # D41: what a request at launch finds, nested, the warning

Every nvim runs as `nvim --embed --clean -n -i NONE` through golden.py's Nvim, attaches an
80x24 UI with ext_linegrid and rgb, and quits at the end of its run. open also attaches 40x24
for the warning, and gives nvim `-u` with an init.lua that it writes. Each run waits until the
1-minute load average is 3 or less, and prints the load it started at. Standard library only.
"""

import argparse
import collections
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "golden"))
import golden  # noqa: E402

golden.NVIM_ARGS = ["--embed", *golden.CLEAN]
ATTACH = ("nvim_ui_attach", 80, 24, {"ext_linegrid": True, "rgb": True})
MAX_LOAD = 3.0


def wait_for_load():
    while (load := os.getloadavg()[0]) > MAX_LOAD:
        print(f"  load {load:.2f} > {MAX_LOAD}, waiting", flush=True)
        time.sleep(15)
    return load


def summary(name, values, unit):
    print(f"{name}: median {statistics.median(values):.2f} {unit}, "
          f"range {min(values):.2f}-{max(values):.2f} {unit}, {len(values)} runs", flush=True)


def wait_for(nv, found, timeout):
    """Reads until found(message) is true for a new message. Returns (message, perf_counter at arrival)."""
    index = nv.wait_for(found, len(nv.msgs), "matching message", timeout)
    return nv.msgs[index][0], time.perf_counter()


def wait_quiet(nv, seconds):
    """Reads until nvim writes nothing for the given seconds."""
    while nv._read(seconds):
        pass


def events(obj):
    if obj[0] == 2 and obj[1] == "redraw":
        for batch in obj[2]:
            for args in batch[1:]:
                yield batch[0], args


def has_flush(obj):
    return any(name == "flush" for name, _ in events(obj))


def mode_change_to(mode):
    return lambda obj: any(name == "mode_change" and args[0] == mode for name, args in events(obj))


def attach(nv):
    first = len(nv.msgs)
    nv.wait_response(nv.request(*ATTACH), first)
    wait_quiet(nv, golden.QUIET)


# D3. "spawn": write nvim_ui_attach right after starting nvim, so the time includes nvim's own
# start. "ready": first wait for the answer to nvim_get_api_info, so nvim has finished what it
# does before it waits for a UI. Both count from writing nvim_ui_attach.
def first_flush(runs, warmup):
    results = {"spawn": [], "ready": []}
    for i in range(warmup + runs):
        for kind in results:
            load = wait_for_load()
            with golden.Nvim([]) as nv:
                if kind == "ready":
                    nv.wait_response(nv.request("nvim_get_api_info"), 0)
                start = time.perf_counter()
                nv.request(*ATTACH)
                _, end = wait_for(nv, has_flush, golden.TIMEOUT)
            ms = (end - start) * 1000
            kept = i >= warmup
            print(f"{kind} run {i + 1}{'' if kept else ' (warmup)'}: {ms:.2f} ms, load {load:.2f}", flush=True)
            if kept:
                results[kind].append(ms)
    for kind, values in results.items():
        summary(f"first flush, {kind}", values, "ms")


# D6. Each start waits until nvim is quiet after the attach, then sends `i` once. Then it sends
# `<Esc>` and `i` in turn, steady times each, waiting for quiet before every key.
def mode_change(starts, steady):
    first_i, esc, ins = [], [], []

    def key(nv, keys, mode):
        start = time.perf_counter()
        nv.request("nvim_input", keys)
        _, end = wait_for(nv, mode_change_to(mode), golden.TIMEOUT)
        wait_quiet(nv, 0.1)
        return (end - start) * 1000

    for i in range(starts):
        load = wait_for_load()
        with golden.Nvim([]) as nv:
            attach(nv)
            first_i.append(key(nv, "i", "insert"))
            for _ in range(steady):
                esc.append(key(nv, "<Esc>", "normal"))
                ins.append(key(nv, "i", "insert"))
        print(f"start {i + 1}: first i {first_i[-1]:.2f} ms, <Esc> "
              f"{' '.join(f'{v:.2f}' for v in esc[-steady:])}, i "
              f"{' '.join(f'{v:.2f}' for v in ins[-steady:])}, load {load:.2f}", flush=True)
    summary("first i after start", first_i, "ms")
    summary("i, steady", ins, "ms")
    summary("<Esc>, steady", esc, "ms")


# D6. macism with no arguments prints the current input source and switches nothing. Each run
# also starts /usr/bin/true the same way, which gives the cost of starting a process from Python.
def macism(runs, warmup):
    results = {"macism": [], "/usr/bin/true": []}
    for i in range(warmup + runs):
        load = wait_for_load()
        for command, values in results.items():
            start = time.perf_counter()
            out = subprocess.run([command], capture_output=True, text=True, check=True).stdout.strip()
            ms = (time.perf_counter() - start) * 1000
            kept = i >= warmup
            print(f"{command} run {i + 1}{'' if kept else ' (warmup)'}: {ms:.2f} ms, printed {out!r}, "
                  f"load {load:.2f}", flush=True)
            if kept:
                values.append(ms)
    for command, values in results.items():
        summary(command, values, "ms")


TERMINAL = """
local chan, scrollback = ...
vim.o.scrollback = scrollback
local start = vim.uv.hrtime()
vim.api.nvim_create_autocmd('TermClose', { once = true, callback = function()
  vim.rpcnotify(chan, 'measure_term_close', (vim.uv.hrtime() - start) / 1e9, vim.v.event.status)
end })
vim.cmd('terminal /usr/bin/seq 1 3000000')
"""

AFTER = """
local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
local last = ''
for _, line in ipairs(lines) do
  if line ~= '' then last = line end
end
return { vim.bo.buftype, vim.bo.scrollback, #lines, last }
"""


def nvim_cpu_seconds(pid):
    out = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    minutes, seconds = out.split(":")
    return int(minutes) * 60 + float(seconds)


# D9. Each run starts nvim, sets scrollback, and runs `:terminal /usr/bin/seq 1 3000000`. The time
# runs from writing the nvim_exec_lua request to the TermClose notification. The run then checks
# that seq exited with 0 and that the buffer ends with seq's last line. macOS's /usr/bin/seq prints
# 30666660 bytes in %g format, so its last line is 3e+06. Both seq calls name /usr/bin/seq, because
# GNU seq earlier on PATH prints 22888896 bytes, and the check would pass on its last line too.
def terminal(rounds, scrollbacks):
    tail = subprocess.run(["sh", "-c", "/usr/bin/seq 1 3000000 | tail -n 1"], capture_output=True, text=True,
                          check=True).stdout.strip()
    results = {sb: [] for sb in scrollbacks}
    for r in range(rounds):
        for sb in scrollbacks:
            load = wait_for_load()
            with golden.Nvim([]) as nv:
                attach(nv)
                first = len(nv.msgs)
                channel = nv.msgs[nv.wait_response(nv.request("nvim_get_api_info"), first)][0][3][0]
                cpu_before = nvim_cpu_seconds(nv.proc.pid)
                python_before = time.process_time()
                start = time.perf_counter()
                nv.request("nvim_exec_lua", TERMINAL, [channel, sb])
                note, end = wait_for(nv, lambda o: o[0] == 2 and o[1] == "measure_term_close", 600)
                seconds = end - start
                cpu = nvim_cpu_seconds(nv.proc.pid) - cpu_before
                python_cpu = time.process_time() - python_before
                wait_quiet(nv, 0.5)
                first = len(nv.msgs)
                buftype, buf_sb, lines, last = nv.msgs[nv.wait_response(nv.request("nvim_exec_lua", AFTER, []), first)][0][3]
            status = note[2][1]
            if (buftype, buf_sb, status, last) != ("terminal", sb, 0, tail):
                raise golden.Fail(f"scrollback {sb}: buffer {buftype}, scrollback {buf_sb}, "
                                  f"exit status {status}, last line {last!r}, seq's last line {tail!r}")
            results[sb].append(seconds)
            print(f"round {r + 1} scrollback {sb}: {seconds:.2f} s (nvim's own clock {note[2][0]:.2f} s), "
                  f"nvim CPU {cpu:.1f} s, python CPU {python_cpu:.1f} s, {lines} lines, load {load:.2f}", flush=True)
    for sb, values in results.items():
        summary(f"scrollback {sb}", values, "s")


def cmdtype_to(cmdtype):
    return lambda obj: obj[0] == 2 and obj[1] == "neovim_gui_cmdtype" and obj[2] == [cmdtype]


DISCARDS = [
    ("insert, <C-c>", "iabc", mode_change_to("normal"), "<C-c>"),
    ("insert, <C-r>=", "iabc", cmdtype_to("="), "<C-r>="),
    ("/, <C-c>", "/abc", cmdtype_to(""), "<C-c>"),
    ("?, <C-c>", "?abc", cmdtype_to(""), "<C-c>"),
    ("input(), <C-c>", ":let x = input('> ')<CR>abc", cmdtype_to(""), "<C-c>"),
    ("/, <C-j>", "/abc", cmdtype_to(""), "<C-j>"),
    ("input() then :sleep 500m, <C-j>", ":let x = input('> ') | sleep 500m<CR>abc", cmdtype_to(""), "<C-j>"),
    ("input() then vim.uv.sleep(500), <C-j>", ":let x = input('> ') | lua vim.uv.sleep(500)<CR>abc",
     cmdtype_to(""), "<C-j>"),
    ("input() then vim.uv.sleep(500), <C-c>", ":let x = input('> ') | lua vim.uv.sleep(500)<CR>abc",
     cmdtype_to(""), "<C-c>"),
]


# D36. Each case types keys that put nvim where the GUI sends keys through the input method, then
# sends a key that takes nvim to where the GUI sends raw keys. The time runs from the read that
# brings the message that turns the route raw to the read that brings the next flush, so it is 0
# when one read brings both. Every nvim starts as the GUI's does, with the cmdline type hook.
def discard_flush(runs):
    for name, keys, turns_raw, leave in DISCARDS:
        gaps, loads, same_message, same_read = [], [], 0, 0
        for _ in range(runs):
            loads.append(wait_for_load())
            with golden.Nvim([]) as nv:
                golden.startup(nv, 80, 24)
                first = len(nv.msgs)
                nv.wait_quiet(nv.request("nvim_input", keys), first)
                first = len(nv.msgs)
                nv.request("nvim_input", leave)
                found = nv.wait_for(turns_raw, first, "message that turns the route raw", golden.TIMEOUT)
                brought = nv.last_read
                flushed = nv.wait_for(has_flush, found, "flush", golden.TIMEOUT)
                gaps.append((nv.last_read - brought) * 1000)
                same_message += flushed == found
                same_read += nv.last_read == brought
        summary(name, gaps, "ms")
        print(f"  flush in the same message {same_message}, in the same read {same_read}, "
              f"load {min(loads):.2f}-{max(loads):.2f}", flush=True)


OPEN_LUA = golden.OPEN.read_text()

# init.lua first moves to its own directory, so a shell that ran $(touch pwned) would leave the
# file next to it. vim.wait processes events, as a plugin manager in init.lua may.
OPEN_INIT = """vim.fn.chdir(vim.fs.dirname(debug.getinfo(1, "S").source:sub(2)))
{wait}vim.api.nvim_create_autocmd("User", {{
	pattern = "NeovimGuiOpen",{nested}
	callback = function(ev)
		for _, path in ipairs(ev.data.paths) do
			vim.cmd("tabedit " .. vim.fn.fnameescape(path))
		end
	end,
}})
"""
OPEN_FOUND = 'return { vim.v.vim_did_enter, #vim.api.nvim_get_autocmds({ event = "User", pattern = "NeovimGuiOpen" }) }'
OPEN_TABS = """
local tabs = {}
for _, tab in ipairs(vim.api.nvim_list_tabpages()) do
	local buf = vim.api.nvim_win_get_buf(vim.api.nvim_tabpage_get_win(tab))
	tabs[#tabs + 1] = { vim.api.nvim_buf_get_name(buf), vim.bo[buf].filetype }
end
return { vim.v.vim_did_enter, tabs, vim.api.nvim_get_mode().mode }
"""
OPEN_NAMES = ["a.lua", "it's a \"file\" $(touch pwned) | %#*.lua"]


def gui_start(nv, cols=80):
    """Sends the GUI's first three requests without waiting for answers (spec.md 「起動の順序」).
    Returns the msgid of nvim_get_api_info."""
    nv.request("nvim_set_client_info", "neovim-gui", {}, "msgpack-rpc", {}, {})
    nv.request("nvim_ui_attach", cols, 24, {"ext_linegrid": True, "rgb": True})
    return nv.request("nvim_get_api_info")


def read_for(nv, seconds):
    """Reads whatever nvim writes for the given seconds."""
    end = time.monotonic() + seconds
    while (left := end - time.monotonic()) > 0:
        nv._read(left)


def tally(name, results, loads):
    counts = ", ".join(f"{result} {n} of {len(loads)}" for result, n in collections.Counter(results).items())
    print(f"{name}: {counts}, load {min(loads):.2f}-{max(loads):.2f}", flush=True)


# D41. Each run starts nvim with an init.lua that defines the NeovimGuiOpen autocmd, and sends the
# GUI's first three requests. "right after": the next request follows nvim_get_api_info at once,
# as Open does when AppKit hands the GUI a file at launch. "1 s after": the GUI was running.
def open_files(runs):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(os.path.realpath(tmp))
        paths = []
        for name in OPEN_NAMES:
            (tmp / name).write_text("local x = 1\n")
            paths.append(str(tmp / name))
        inits = {}
        for label, wait, nested in [("flat", "", ""), ("nested", "", " nested = true,"),
                                    ("wait", "vim.wait(300, function() return false end)\n", "")]:
            inits[label] = tmp / f"init_{label}.lua"
            inits[label].write_text(OPEN_INIT.format(wait=wait, nested=nested))

        print("[vim_did_enter, autocmds] when nvim_exec_lua runs, by when the GUI sends it:", flush=True)
        for name, init, answered in [("right after nvim_get_api_info", "flat", False),
                                     ("after the nvim_get_api_info response", "flat", True),
                                     ("after the response, init.lua runs vim.wait(300) first", "wait", True)]:
            results, loads = [], []
            for _ in range(runs):
                loads.append(wait_for_load())
                with golden.Nvim(["-u", str(inits[init])]) as nv:
                    api_info = gui_start(nv)
                    if answered:
                        nv.wait_response(api_info, 0)
                    index = nv.wait_response(nv.request("nvim_exec_lua", OPEN_FOUND, []), 0)
                    results.append(str(nv.msgs[index][0][3]))
            tally(f"  {name}", results, loads)

        print("open.lua with two .lua paths, and init.lua's autocmd runs :tabedit on each; "
              "[vim_did_enter, paths unchanged, filetypes, mode]:", flush=True)
        for init in ["nested", "flat"]:
            for name, wait in [("right after nvim_get_api_info", 0.0), ("1 s after", 1.0)]:
                results, loads = [], []
                for _ in range(runs):
                    loads.append(wait_for_load())
                    with golden.Nvim(["-u", str(inits[init])]) as nv:
                        gui_start(nv)
                        read_for(nv, wait)
                        nv.request("nvim_exec_lua", OPEN_LUA, [paths])
                        read_for(nv, 0.5)
                        index = nv.wait_response(nv.request("nvim_exec_lua", OPEN_TABS, []), 0)
                        entered, tabs, mode = nv.msgs[index][0][3]
                    opened = tabs[1:]
                    results.append(str([entered, [t[0] for t in opened] == paths, [t[1] for t in opened], mode]))
                tally(f"  {init}, {name}", results, loads)
        made = [str(p) for p in (tmp / "pwned", Path("/pwned")) if p.exists()]
        print(f"pwned: {', '.join(made) or 'not made'}", flush=True)

    print("nvim_get_mode 0.5 s after open.lua finds no autocmd, 1 s after the GUI's first requests:", flush=True)
    for cols in [80, 40]:
        results, loads = [], []
        for _ in range(runs):
            loads.append(wait_for_load())
            with golden.Nvim([]) as nv:
                gui_start(nv, cols)
                read_for(nv, 1.0)
                nv.request("nvim_exec_lua", OPEN_LUA, [["/tmp/a.lua"]])
                read_for(nv, 0.5)
                index = nv.wait_response(nv.request("nvim_get_mode"), 0)
                mode = nv.msgs[index][0][3]
                # Enter ends the hit-enter prompt, so nvim takes the qa! that closes it.
                nv.request("nvim_input", "<CR>")
            results.append(str(mode))
        tally(f"  {cols} columns", results, loads)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("first-flush")
    p.add_argument("--runs", type=int, default=15)
    p.add_argument("--warmup", type=int, default=2)
    p = sub.add_parser("mode-change")
    p.add_argument("--starts", type=int, default=12)
    p.add_argument("--steady", type=int, default=5)
    p = sub.add_parser("macism")
    p.add_argument("--runs", type=int, default=10)
    p.add_argument("--warmup", type=int, default=2)
    p = sub.add_parser("terminal")
    p.add_argument("--rounds", type=int, default=5)
    p.add_argument("--scrollback", type=int, nargs="+", default=[1, 10000, 100000])
    p = sub.add_parser("discard-flush")
    p.add_argument("--runs", type=int, default=10)
    p = sub.add_parser("open")
    p.add_argument("--runs", type=int, default=10)
    args = parser.parse_args()

    version = golden.nvim_version()
    print(f"{version}, load {' '.join(f'{x:.2f}' for x in os.getloadavg())}", flush=True)
    if args.command == "first-flush":
        first_flush(args.runs, args.warmup)
    elif args.command == "mode-change":
        mode_change(args.starts, args.steady)
    elif args.command == "macism":
        macism(args.runs, args.warmup)
    elif args.command == "discard-flush":
        discard_flush(args.runs)
    elif args.command == "open":
        open_files(args.runs)
    else:
        terminal(args.rounds, args.scrollback)
    return 0


if __name__ == "__main__":
    sys.exit(main())
