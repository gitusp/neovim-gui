#!/usr/bin/env python3
"""Measures what docs/decisions.md records about nvim in D3, D6, D9, D36, D42, D67, and D68.

    python3 tools/measure.py first-flush   # D3: from nvim_ui_attach to the first flush
    python3 tools/measure.py mode-change   # D6: from nvim_input to its mode_change
    python3 tools/measure.py macism        # D6: starting macism, next to starting /usr/bin/true
    python3 tools/measure.py terminal      # D9: :terminal /usr/bin/seq 1 3000000 at three scrollback values
    python3 tools/measure.py discard-flush # D36: from the message that turns the route raw to the next flush
    python3 tools/measure.py open          # D42: what a request at launch finds, and nested
    python3 tools/measure.py drop          # D67: what a job in Terminal mode reads when init.lua pastes dropped paths
    python3 tools/measure.py mouse         # D68: what nvim does with nvim_input_mouse, and when it sends mouse_on and mouse_off
    python3 tools/measure.py link          # D68, D69: what gx, the right-click menu, and asking the GUI for a cell's url open

Every nvim runs as `nvim --embed --clean -n -i NONE` through golden.py's Nvim, attaches an
80x24 UI with ext_linegrid and rgb, and quits at the end of its run. open and drop give nvim `-u`
with an init.lua that they write. mouse attaches 40x10. link replaces vim.ui.open so that nothing opens, and answers neovim_gui_url from the url in hl_attr_define as the GUI would. Each run waits until the 1-minute load average is 3 or less, and prints
the load it started at. Standard library only.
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
    return nv.msgs[index], time.perf_counter()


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
    nv.wait_response(nv.request(*ATTACH))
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
                    nv.wait_response(nv.request("nvim_get_api_info"))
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
                channel = nv.msgs[nv.wait_response(nv.request("nvim_get_api_info"))][3][0]
                cpu_before = nvim_cpu_seconds(nv.proc.pid)
                python_before = time.process_time()
                start = time.perf_counter()
                nv.request("nvim_exec_lua", TERMINAL, [channel, sb])
                note, end = wait_for(nv, lambda o: o[0] == 2 and o[1] == "measure_term_close", 600)
                seconds = end - start
                cpu = nvim_cpu_seconds(nv.proc.pid) - cpu_before
                python_cpu = time.process_time() - python_before
                wait_quiet(nv, 0.5)
                buftype, buf_sb, lines, last = nv.msgs[nv.wait_response(nv.request("nvim_exec_lua", AFTER, []))][3]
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
                nv.wait_quiet(nv.request("nvim_input", keys))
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

OPEN_INIT = """vim.fn.chdir("{pwned_dir}")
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


def gui_start(nv):
    nv.request("nvim_set_client_info", "neovim-gui", {}, "msgpack-rpc", {}, {})
    nv.request(*ATTACH)
    return nv.request("nvim_get_api_info")


def read_for(nv, seconds):
    end = time.monotonic() + seconds
    while (left := end - time.monotonic()) > 0:
        nv._read(left)


def tally(name, results, loads):
    counts = ", ".join(f"{result} {n} of {len(loads)}" for result, n in collections.Counter(results).items())
    print(f"{name}: {counts}, load {min(loads):.2f}-{max(loads):.2f}", flush=True)


# D42.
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
            inits[label].write_text(OPEN_INIT.format(pwned_dir=tmp, wait=wait, nested=nested))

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
                        nv.wait_response(api_info)
                    index = nv.wait_response(nv.request("nvim_exec_lua", OPEN_FOUND, []))
                    results.append(str(nv.msgs[index][3]))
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
                        nv.request("nvim_exec_lua", OPEN_LUA, ["NeovimGuiOpen", paths])
                        read_for(nv, 0.5)
                        index = nv.wait_response(nv.request("nvim_exec_lua", OPEN_TABS, []))
                        entered, tabs, mode = nv.msgs[index][3]
                    opened = tabs[1:]
                    results.append(str([entered, [t[0] for t in opened] == paths, [t[1] for t in opened], mode]))
                tally(f"  {init}, {name}", results, loads)
        pwned = tmp / "pwned"
        print(f"pwned: {pwned if pwned.exists() else 'not made'}", flush=True)


# D67. The job turns on bracketed paste, as Claude Code does, and keeps every byte it reads.
DROP_RECORDER = """import os, sys, tty
tty.setraw(0)
os.write(1, b"\\x1b[?2004hready\\r\\n")
with open(sys.argv[1], "ab", buffering=0) as f:
	while chunk := os.read(0, 4096):
		f.write(chunk)
"""
DROP_INIT = """vim.api.nvim_create_autocmd("User", {
	pattern = "NeovimGuiDrop",
	callback = function(ev)
		if vim.api.nvim_get_mode().mode == "t" then
			local quoted = vim.tbl_map(vim.fn.shellescape, ev.data.paths)
			vim.api.nvim_paste(table.concat(quoted, " "), false, -1)
		end
	end,
})
"""
DROP_FIRE = 'vim.api.nvim_exec_autocmds("User", { pattern = "NeovimGuiDrop", data = { paths = ... }, modeline = false })'
DROP_NAMES = ["Screenshot 2026-12-11 at 10.00.00.png", "it's here.png"]


def drop(runs):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(os.path.realpath(tmp))
        init = tmp / "init.lua"
        init.write_text(DROP_INIT)
        recorder = tmp / "recorder.py"
        recorder.write_text(DROP_RECORDER)
        paths = [str(tmp / name) for name in DROP_NAMES]
        quoted = " ".join("'" + path.replace("'", "'\\''") + "'" for path in paths)
        expected = b"\x1b[200~" + quoted.encode() + b"\x1b[201~"
        print("init.lua's NeovimGuiDrop autocmd pastes the quoted paths; [mode before, mode after, "
              "the job read exactly the paths in bracketed paste]:", flush=True)
        results, loads = [], []
        for run in range(runs):
            loads.append(wait_for_load())
            received = tmp / f"received{run}"
            with golden.Nvim(["-u", str(init)]) as nv:
                gui_start(nv)
                nv.wait_response(nv.request("nvim_command", f"terminal python3 -I {recorder} {received}"))
                read_for(nv, 0.5)
                nv.wait_response(nv.request("nvim_input", "i"))
                read_for(nv, 0.3)
                before = nv.msgs[nv.wait_response(nv.request("nvim_get_mode"))][3]["mode"]
                nv.wait_response(nv.request("nvim_exec_lua", DROP_FIRE, [paths]))
                read_for(nv, 0.5)
                after = nv.msgs[nv.wait_response(nv.request("nvim_get_mode"))][3]["mode"]
            got = received.read_bytes() if received.exists() else b""
            results.append(str([before, after, got == expected]))
        tally("  in Terminal mode", results, loads)


# D68.
MOUSE_ATTACH = ("nvim_ui_attach", 40, 10, {"ext_linegrid": True, "rgb": True})
MOUSE_LINES = "vim.api.nvim_buf_set_lines(0, 0, -1, false, vim.fn.map(vim.fn.range(1, 100), '\"line \" .. v:val .. \" word other\"'))"
MOUSE_STATE = ("return { vim.api.nvim_get_mode().mode, vim.api.nvim_win_get_cursor(0), vim.fn.line('w0'), vim.g.hit or '', "
               "vim.api.nvim_get_current_line() }")


def mouse_start(nv, setup):
    nv.request("nvim_set_client_info", "neovim-gui", {}, "msgpack-rpc", {}, {})
    nv.wait_response(nv.request(*MOUSE_ATTACH))
    read_for(nv, 0.3)
    nv.wait_response(nv.request("nvim_exec_lua", MOUSE_LINES + "\n" + setup, []))
    read_for(nv, 0.2)


def mouse_send(nv, events):
    for event in events:
        if event == "sleep":
            read_for(nv, 0.6)
        elif event[0] == "input":
            nv.wait_response(nv.request("nvim_input", event[1]))
        else:
            nv.wait_response(nv.request("nvim_input_mouse", *event))


MOUSE_AB = "vim.o.mouse = 'a'; vim.keymap.set('n', 'ab', function() vim.g.hit = 'ab' end)"


def click(row, col, modifier=""):
    return [("left", "press", modifier, 0, row, col), ("left", "release", modifier, 0, row, col)]


# A 2x heading "AB" as markdown-style.nvim marks one. Row 1 is the reserved row; row 2 is A, pad, B, pad.
MOUSE_HEADING = """vim.o.mouse = 'a'
vim.api.nvim_buf_set_lines(0, 0, -1, false, { "x", "AB", "y" })
vim.api.nvim_set_hl(0, "NeovimGuiScale200", { bold = true })
vim.api.nvim_set_hl(0, "NeovimGuiScalePad", { bold = true })
local ns = vim.api.nvim_create_namespace("heading")
local pad = { { " ", "NeovimGuiScalePad" } }
vim.api.nvim_buf_set_extmark(0, ns, 1, 0, { end_col = 2, hl_group = "NeovimGuiScale200", virt_lines_above = true, virt_lines = { pad } })
vim.api.nvim_buf_set_extmark(0, ns, 1, 1, { virt_text = pad, virt_text_pos = "inline" })
vim.api.nvim_buf_set_extmark(0, ns, 1, 2, { virt_text = pad, virt_text_pos = "inline" })
"""


MOUSE_CASES = [
    ("mouse=, normal, click (3, 10)", "vim.o.mouse = ''", "", click(3, 10)),
    ("mouse=, insert, click (3, 10)", "vim.o.mouse = ''", "i", click(3, 10)),
    ("mouse=, normal, wheel down twice at (3, 10)", "vim.o.mouse = ''", "", [("wheel", "down", "", 0, 3, 10)] * 2),
    ("mouse=a, normal, click (3, 10)", "vim.o.mouse = 'a'", "", click(3, 10)),
    ("mouse=a, insert, click (3, 10)", "vim.o.mouse = 'a'", "i", click(3, 10)),
    ("mouse=a, normal, wheel down twice at (3, 10)", "vim.o.mouse = 'a'", "", [("wheel", "down", "", 0, 3, 10)] * 2),
    ("mouse=a, click (50, 99), outside the grid", "vim.o.mouse = 'a'", "", click(50, 99)),
    ("mouse=a, press (2, 5), drag (3, 8) (4, 12), release", "vim.o.mouse = 'a'", "",
     [("left", "press", "", 0, 2, 5), ("left", "drag", "", 0, 3, 8), ("left", "drag", "", 0, 4, 12),
      ("left", "release", "", 0, 4, 12)]),
    ("mouse=a, click (3, 7) twice", "vim.o.mouse = 'a'", "", click(3, 7) * 2),
    ("mouse=a, click (3, 7) three times", "vim.o.mouse = 'a'", "", click(3, 7) * 3),
    ("mouse=a, click (3, 7) twice, 0.6 s apart", "vim.o.mouse = 'a'", "", click(3, 7) + ["sleep"] + click(3, 7)),
    ("mouse=a, M-C-S-D- click, <M-C-S-D-LeftMouse> mapped",
     "vim.o.mouse = 'a'; vim.keymap.set('n', '<M-C-S-D-LeftMouse>', function() vim.g.hit = 'mapped' end)", "",
     click(3, 7, "M-C-S-D-")),
    ("mouse=a, move, mousemoveevent off, <MouseMove> mapped",
     "vim.o.mouse = 'a'; vim.keymap.set('n', '<MouseMove>', function() vim.g.hit = 'mapped' end)", "",
     [("move", "", "", 0, 4, 4)]),
    ("mouse=a, ab mapped, a then b", MOUSE_AB, "", [("input", "a"), ("input", "b")]),
    ("mouse=a, ab mapped, a, move, then b", MOUSE_AB, "", [("input", "a"), ("move", "", "", 0, 4, 4), ("input", "b")]),
] + [(f"2x heading AB, {mode}, click {cell}", MOUSE_HEADING, keys, click(*cell))
     for mode, keys in [("normal", ""), ("insert", "i")]
     for cell in [(2, 0), (2, 1), (2, 2), (2, 3), (1, 0), (1, 2), (2, 4)]]


def counted(key, more=""):
    return ("vim.o.mouse = 'a'; vim.o.mousemoveevent = true; vim.g.hit = 0; " + more
            + f"vim.keymap.set('n', '{key}', function() vim.g.hit = vim.g.hit + 1 end)")


def at(button, action, row, col):
    return (button, action, "", 0, row, col)


# A drag or a move on the cell of the press, drag, release, or move before it. g:hit counts the runs of the mapping.
MOVE = at("move", "", 4, 4)
MOUSE_AB_MOVES = MOUSE_AB + "; vim.o.mousemoveevent = true"
MOUSE_CASES += [
    ("<LeftDrag> counted, press (3, 5), drag (3, 5) three times", counted("<LeftDrag>"), "",
     [at("left", "press", 3, 5)] + [at("left", "drag", 3, 5)] * 3),
    ("<LeftDrag> counted, press (3, 5), drag (3, 6) (3, 6) (3, 7)", counted("<LeftDrag>"), "",
     [at("left", "press", 3, 5), at("left", "drag", 3, 6), at("left", "drag", 3, 6), at("left", "drag", 3, 7)]),
    ("<MouseMove> counted, move (4, 4) three times", counted("<MouseMove>"), "", [MOVE] * 3),
    ("<MouseMove> counted, move (4, 4) (4, 5) (4, 4)", counted("<MouseMove>"), "", [MOVE, at("move", "", 4, 5), MOVE]),
    ("<MouseMove> counted, click (4, 4), move (4, 4)", counted("<MouseMove>"), "", click(4, 4) + [MOVE]),
    ("<MouseMove> counted, wheel down at (4, 4), move (4, 4)", counted("<MouseMove>"), "",
     [at("wheel", "down", 4, 4), MOVE]),
    ("ab mapped, move (4, 4), a, move (4, 4), then b", MOUSE_AB_MOVES, "", [MOVE, ("input", "a"), MOVE, ("input", "b")]),
    ("ab mapped, move (4, 4), a, move (4, 5), then b", MOUSE_AB_MOVES, "",
     [MOVE, ("input", "a"), at("move", "", 4, 5), ("input", "b")]),
    ("ab mapped, click (4, 4), a, drag (4, 4), then b", MOUSE_AB_MOVES, "",
     click(4, 4) + [("input", "a"), at("left", "drag", 4, 4), ("input", "b")]),
] + [(f"<{key}Mouse> a no-op, <{key}Drag> counted, press (3, 5), drag (3, 5) (3, 5) (3, 6)",
      counted(f"<{key}Drag>", f"vim.keymap.set('n', '<{key}Mouse>', '<Nop>'); "), "",
      [at(key.lower(), "press", 3, 5)] + [at(key.lower(), "drag", 3, 5)] * 2 + [at(key.lower(), "drag", 3, 6)])
     for key in ["Right", "Middle", "X1", "X2"]]

MOUSE_SESSION = [
    ("vim.o.mouse = ''", None), ("vim.o.mouse = 'a'", None), ("vim.o.mouse = 'n'", None), (None, "i"),
    (None, "<Esc>"), (None, ":"), (None, "<Esc>"), ("vim.o.mouse = 'nvi'; vim.cmd.terminal('cat')", None),
    (None, "i"), (None, "<C-\\><C-n>"),
]


MOUSE_SESSIONS = [
    ("--clean, so mouse=nvi at attach", [], MOUSE_SESSION),
    ("-c 'set mouse='", ["-c", "set mouse="], [("vim.o.mouse = 'a'", None)]),
    ("mouse=nvi, Terminal mode from the cmdline", [],
     [("vim.cmd.terminal('cat')", None), (None, ":"), (None, "startinsert<CR>"), (None, "<C-\\><C-n>")]),
    ("mouse=i, Terminal mode from normal", [],
     [("vim.o.mouse = 'i'; vim.cmd.terminal('cat')", None), (None, "i"), (None, "<C-\\><C-n>")]),
    ("mouse=c, Terminal mode from the cmdline", [],
     [("vim.o.mouse = 'c'; vim.cmd.terminal('cat')", None), (None, ":"), (None, "startinsert<CR>"),
      (None, "<C-\\><C-n>")]),
]


def mouse_events(msgs):
    names = []
    for msg in msgs:
        for name, args in events(msg):
            if name in ("mouse_on", "mouse_off"):
                names.append(name)
            elif name == "mode_change":
                names.append(args[0])
    return names


def mouse(runs):
    print("[mode, cursor, first line on screen, g:hit] before and after nvim_input_mouse; 40x10, 100 lines:", flush=True)
    for name, setup, keys, sent in MOUSE_CASES:
        results, loads = [], []
        for _ in range(runs):
            loads.append(wait_for_load())
            with golden.Nvim([]) as nv:
                mouse_start(nv, setup)
                if keys:
                    nv.wait_response(nv.request("nvim_input", keys))
                    read_for(nv, 0.2)
                before = nv.msgs[nv.wait_response(nv.request("nvim_exec_lua", MOUSE_STATE, []))][3]
                mouse_send(nv, sent)
                read_for(nv, 0.3)
                after = nv.msgs[nv.wait_response(nv.request("nvim_exec_lua", MOUSE_STATE, []))][3]
            results.append(f"{before} -> {after}")
        tally(f"  {name}", results, loads)

    print("mouse_on, mouse_off, and mode_change in what nvim sends after each step:", flush=True)
    for label, args, session in MOUSE_SESSIONS:
        results, loads = [], []
        for _ in range(runs):
            loads.append(wait_for_load())
            with golden.Nvim(args) as nv:
                nv.request("nvim_set_client_info", "neovim-gui", {}, "msgpack-rpc", {}, {})
                first = len(nv.msgs)
                nv.wait_response(nv.request(*MOUSE_ATTACH))
                read_for(nv, 0.3)
                steps = [("attach", mouse_events(nv.msgs[first:]))]
                for lua, keys in session:
                    first = len(nv.msgs)
                    if lua:
                        nv.wait_response(nv.request("nvim_exec_lua", lua, []))
                    else:
                        nv.wait_response(nv.request("nvim_input", keys))
                    read_for(nv, 0.3)
                    steps.append((lua or keys, mouse_events(nv.msgs[first:])))
            results.append(str(steps))
        tally(f"  {label}", results, loads)


# D68, opening links.
LINK_SETUP = """vim.ui.open = function(url) vim.g.opened = (vim.g.opened or '') .. url .. ' '; return nil, nil end
vim.keymap.set('n', '<D-LeftMouse>', '<LeftMouse>gx', { remap = true })
vim.keymap.set('t', '<D-LeftMouse>', '<C-\\\\><C-n><LeftMouse>gx', { remap = true })
"""
LINK_MD = ("vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'see [docs](https://neovim.io/doc/) now' }); "
           "vim.bo.filetype = 'markdown'; vim.treesitter.start(0, 'markdown')")
LINK_TXT = "vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'see https://example.com/a?b=1 here' })"
LINK_TERM = (r"""vim.cmd.terminal([[sh -c "printf 'see https://example.com/t here\n'; """
             r"""printf '\033]8;;https://example.com/osc\033\\\\osc8link\033]8;;\033\\\\\n'; sleep 30"]])""")
LINK_STATE = "return { vim.api.nvim_get_mode().mode, vim.g.opened or '' }"
LINK_CASES = [
    ("D-click, markdown link text 'docs'", LINK_MD, "", "D-", 0, 6),
    ("click without D-, markdown link text 'docs'", LINK_MD, "", "", 0, 6),
    ("D-click, URL in a text buffer", LINK_TXT, "", "D-", 0, 10),
    ("D-click, URL in a terminal buffer, normal mode", LINK_TERM, "<C-\\><C-n>", "D-", 0, 10),
    ("D-click, URL in a terminal buffer, Terminal mode", LINK_TERM, "i", "D-", 0, 10),
    ("D-click, OSC 8 link 'osc8link' in a terminal buffer", LINK_TERM, "<C-\\><C-n>", "D-", 1, 2),
    ("right-click menu, markdown link text 'docs'", LINK_MD, "", "right", 0, 6),
    ("right-click menu, URL in a text buffer", LINK_TXT, "", "right", 0, 10),
    ("right-click menu, URL in a terminal buffer, normal mode", LINK_TERM, "<C-\\><C-n>", "right", 0, 10),
    ("right-click menu, the word 'see'", LINK_TXT, "", "right", 0, 1),
]


# D69: the init.lua from spec.md's リンク, with vim.ui.open replaced.
LINK_ASK = """vim.ui.open = function(url) vim.g.opened = (vim.g.opened or '') .. url .. ' '; return nil, nil end
local function gui_channel()
	for _, ui in ipairs(vim.api.nvim_list_uis()) do
		local client = vim.api.nvim_get_chan_info(ui.chan).client
		if client and client.name == "neovim-gui" then
			return ui.chan
		end
	end
end

vim.keymap.set({ "n", "t" }, "<D-LeftMouse>", function()
	local pos = vim.fn.getmousepos()
	local chan = gui_channel()
	local url = chan and vim.rpcrequest(chan, "neovim_gui_url", pos.screenrow - 1, pos.screencol - 1)
	if url and url ~= vim.NIL then
		vim.ui.open(url)
		return
	end
	local keys = vim.api.nvim_get_mode().mode == "t" and "<C-\\\\><C-n><LeftMouse>gx" or "<LeftMouse>gx"
	vim.api.nvim_feedkeys(vim.keycode(keys), "m", false)
end)
"""
LINK_OSC = (r"""vim.cmd.terminal([[sh -c "printf 'go \033]8;;https://example.com/osc\033\\\\osc8link"""
            r"""\033]8;;\033\\\\ back https://example.com/t\n'; sleep 30"]])""")
LINK_ASK_CASES = [
    ("D-click, OSC 8 link 'osc8link', Terminal mode", LINK_OSC, "i", 0, 5),
    ("D-click, OSC 8 link 'osc8link', normal mode", LINK_OSC, "<C-\\><C-n>", 0, 5),
    ("D-click, 'back' after the link, Terminal mode", LINK_OSC, "i", 0, 13),
    ("D-click, plain URL after the link, Terminal mode", LINK_OSC, "i", 0, 20),
    ("D-click, plain URL after the link, normal mode", LINK_OSC, "<C-\\><C-n>", 0, 20),
    ("D-click, markdown link text 'docs'", LINK_MD, "", 0, 6),
    ("D-click, URL in a text buffer", LINK_TXT, "", 0, 10),
]


class Cells:
    """What the GUI keeps to answer neovim_gui_url: each cell's hl id, and the url of each hl id."""

    def __init__(self):
        self.hl, self.urls, self.seen, self.asked = {}, {}, 0, []

    def feed(self, nv):
        for msg in nv.msgs[self.seen:]:
            if msg[0] == 0:
                _, msgid, method, params = msg
                url = self.urls.get(self.hl.get(tuple(params))) if method == "neovim_gui_url" else None
                self.asked.append(url)
                nv._send([1, msgid, None, url])
            elif msg[0] == 2 and msg[1] == "redraw":
                for event in msg[2]:
                    if event[0] == "hl_attr_define":
                        for hl_id, rgb, *_ in event[1:]:
                            if "url" in rgb:
                                self.urls[hl_id] = rgb["url"]
                    elif event[0] == "grid_clear":
                        self.hl.clear()
                    elif event[0] == "grid_line":
                        for _, row, col, cells, *_ in event[1:]:
                            hl_id = 0
                            for cell in cells:
                                hl_id = cell[1] if len(cell) > 1 else hl_id
                                for _ in range(cell[2] if len(cell) > 2 else 1):
                                    self.hl[(row, col)] = hl_id
                                    col += 1
        self.seen = len(nv.msgs)


def link_ask(runs):
    print("spec.md's init.lua asks the GUI for the url under a D- click; [what the GUI answered, mode after, "
          "what vim.ui.open got]:", flush=True)
    for name, setup, keys, row, col in LINK_ASK_CASES:
        results, loads = [], []
        for _ in range(runs):
            loads.append(wait_for_load())
            cells = Cells()
            with golden.Nvim([]) as nv:
                gui_start(nv)
                nv.wait_response(nv.request("nvim_exec_lua", LINK_ASK + setup, []))
                read_for(nv, 0.8)
                cells.feed(nv)
                if keys:
                    nv.wait_response(nv.request("nvim_input", keys))
                    read_for(nv, 0.3)
                    cells.feed(nv)
                for action in ("press", "release"):
                    nv.request("nvim_input_mouse", "left", action, "D-", 0, row, col)
                end = time.monotonic() + 1.0
                while time.monotonic() < end:
                    read_for(nv, 0.05)
                    cells.feed(nv)
                state = nv.msgs[nv.wait_response(nv.request("nvim_exec_lua", LINK_STATE, []))][3]
            results.append(str([cells.asked] + state))
        tally(f"  {name}", results, loads)


def grid_rows(msgs):
    rows = {}
    for msg in msgs:
        if msg[0] != 2 or msg[1] != "redraw":
            continue
        for event in msg[2]:
            if event[0] != "grid_line":
                continue
            for _, row, col, cells, *_ in event[1:]:
                line = rows.setdefault(row, [" "] * 80)
                for cell in cells:
                    for _ in range(cell[2] if len(cell) > 2 else 1):
                        if col < 80:
                            line[col] = cell[0]
                        col += 1
    return {row: "".join(line).strip() for row, line in rows.items()}


def link(runs):
    print("[mode after, what vim.ui.open got]; a right-click picks Open in web browser when the menu shows it:", flush=True)
    for name, setup, keys, how, row, col in LINK_CASES:
        results, loads = [], []
        for _ in range(runs):
            loads.append(wait_for_load())
            with golden.Nvim([]) as nv:
                gui_start(nv)
                nv.wait_response(nv.request("nvim_exec_lua", LINK_SETUP + setup, []))
                read_for(nv, 0.8)
                if keys:
                    nv.wait_response(nv.request("nvim_input", keys))
                    read_for(nv, 0.3)
                start = len(nv.msgs)
                button, mod = ("right", "") if how == "right" else ("left", how)
                for action in ("press", "release"):
                    nv.wait_response(nv.request("nvim_input_mouse", button, action, mod, 0, row, col))
                read_for(nv, 0.5)
                menu = None
                if how == "right":
                    items = [text for r, text in sorted(grid_rows(nv.msgs[start:]).items()) if r > row and text]
                    menu = next((i for i, text in enumerate(items) if "Open in web browser" in text), None)
                    keys = "<Esc>" if menu is None else "<Down>" * (menu + 1) + "<CR>"
                    nv.wait_response(nv.request("nvim_input", keys))
                    read_for(nv, 0.5)
                state = nv.msgs[nv.wait_response(nv.request("nvim_exec_lua", LINK_STATE, []))][3]
            results.append(str(state + (["no item"] if how == "right" and menu is None else [])))
        tally(f"  {name}", results, loads)
    link_ask(runs)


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
    p = sub.add_parser("drop")
    p.add_argument("--runs", type=int, default=10)
    p = sub.add_parser("link")
    p.add_argument("--runs", type=int, default=5)
    p = sub.add_parser("mouse")
    p.add_argument("--runs", type=int, default=5)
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
    elif args.command == "drop":
        drop(args.runs)
    elif args.command == "mouse":
        mouse(args.runs)
    elif args.command == "link":
        link(args.runs)
    else:
        terminal(args.rounds, args.scrollback)
    return 0


if __name__ == "__main__":
    sys.exit(main())
