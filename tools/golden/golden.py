#!/usr/bin/env python3
"""Record and verify the golden fixtures under golden/.

    python3 tools/golden/golden.py record [scenario...]
    python3 tools/golden/golden.py check

Standard library only. The format and the rules live in docs/testing.md.
"""

import argparse
import os
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GOLDEN = ROOT / "golden"
REDRAW = GOLDEN / "redraw"
CMDTYPE_HOOK = ROOT / "crates" / "core" / "src" / "cmdtype_hook.lua"
OPEN = ROOT / "crates" / "core" / "src" / "open.lua"
NVIM = "nvim"
CLEAN = ["--clean", "-n", "-i", "NONE"]
NVIM_ARGS = ["--embed", *CLEAN, "--cmd", "set shell=/bin/sh shortmess+=I"]

# A step is over once nvim has answered the step's request, has written only
# whole messages, and then writes nothing for QUIET seconds. Measured on nvim
# 0.12.6 over 5 runs of every scenario: the first byte arrives within 31 ms of a
# request (attach, during startup) and no gap between chunks exceeds 19 ms.
QUIET = 0.2
TIMEOUT = 10.0


class Fail(Exception):
    pass


def load_toml(path):
    try:
        return tomllib.loads(path.read_text())
    except tomllib.TOMLDecodeError as e:
        raise Fail(f"{path.relative_to(ROOT)}: {e}")


# ---------------------------------------------------------------- msgpack


class Ext:
    def __init__(self, code, data):
        self.code = code
        self.data = data

    def __repr__(self):
        return f"Ext({self.code}, {self.data!r})"


class Incomplete(Exception):
    pass


def pack(obj):
    if obj is None:
        return b"\xc0"
    if obj is True:
        return b"\xc3"
    if obj is False:
        return b"\xc2"
    if isinstance(obj, int):
        if 0 <= obj < 0x80:
            return bytes([obj])
        if -32 <= obj < 0:
            return struct.pack(">b", obj)
        if obj >= 0:
            for tag, fmt, limit in ((0xCC, ">B", 1 << 8), (0xCD, ">H", 1 << 16), (0xCE, ">I", 1 << 32), (0xCF, ">Q", 1 << 64)):
                if obj < limit:
                    return bytes([tag]) + struct.pack(fmt, obj)
        for tag, fmt, limit in ((0xD0, ">b", 1 << 7), (0xD1, ">h", 1 << 15), (0xD2, ">i", 1 << 31), (0xD3, ">q", 1 << 63)):
            if -limit <= obj:
                return bytes([tag]) + struct.pack(fmt, obj)
        raise ValueError(f"integer out of range: {obj}")
    if isinstance(obj, float):
        return b"\xcb" + struct.pack(">d", obj)
    if isinstance(obj, str):
        data = obj.encode("utf-8")
        n = len(data)
        if n < 32:
            return bytes([0xA0 | n]) + data
        return _sized(n, 0xD9, 0xDA, 0xDB) + data
    if isinstance(obj, (bytes, bytearray)):
        return _sized(len(obj), 0xC4, 0xC5, 0xC6) + bytes(obj)
    if isinstance(obj, (list, tuple)):
        n = len(obj)
        head = bytes([0x90 | n]) if n < 16 else _sized(n, None, 0xDC, 0xDD)
        return head + b"".join(pack(x) for x in obj)
    if isinstance(obj, dict):
        n = len(obj)
        head = bytes([0x80 | n]) if n < 16 else _sized(n, None, 0xDE, 0xDF)
        return head + b"".join(pack(k) + pack(v) for k, v in obj.items())
    raise TypeError(f"cannot pack {type(obj).__name__}")


def _sized(n, tag8, tag16, tag32):
    if tag8 is not None and n < 1 << 8:
        return bytes([tag8, n])
    if n < 1 << 16:
        return bytes([tag16]) + struct.pack(">H", n)
    return bytes([tag32]) + struct.pack(">I", n)


_FIXED = {
    0xCA: ">f", 0xCB: ">d",
    0xCC: ">B", 0xCD: ">H", 0xCE: ">I", 0xCF: ">Q",
    0xD0: ">b", 0xD1: ">h", 0xD2: ">i", 0xD3: ">q",
}
_LENGTH = {0xC4: ">B", 0xC5: ">H", 0xC6: ">I", 0xC7: ">B", 0xC8: ">H", 0xC9: ">I",
           0xD9: ">B", 0xDA: ">H", 0xDB: ">I", 0xDC: ">H", 0xDD: ">I", 0xDE: ">H", 0xDF: ">I"}
_FIXEXT = {0xD4: 1, 0xD5: 2, 0xD6: 4, 0xD7: 8, 0xD8: 16}


def _take(buf, pos, n):
    if pos + n > len(buf):
        raise Incomplete
    return bytes(buf[pos:pos + n]), pos + n


def _struct(buf, pos, fmt):
    raw, pos = _take(buf, pos, struct.calcsize(fmt))
    return struct.unpack(fmt, raw)[0], pos


def unpack(buf, pos=0):
    """Decode one object at buf[pos:]. Returns (object, end). Raises Incomplete."""
    tag, pos = _struct(buf, pos, ">B")
    if tag <= 0x7F:
        return tag, pos
    if tag >= 0xE0:
        return tag - 0x100, pos
    if tag <= 0x8F:
        return _map(buf, pos, tag & 0x0F)
    if tag <= 0x9F:
        return _array(buf, pos, tag & 0x0F)
    if tag <= 0xBF:
        return _text(buf, pos, tag & 0x1F)
    if tag == 0xC0:
        return None, pos
    if tag == 0xC2:
        return False, pos
    if tag == 0xC3:
        return True, pos
    if tag in _FIXED:
        return _struct(buf, pos, _FIXED[tag])
    if tag in _FIXEXT:
        code, pos = _struct(buf, pos, ">b")
        data, pos = _take(buf, pos, _FIXEXT[tag])
        return Ext(code, data), pos
    if tag in _LENGTH:
        n, pos = _struct(buf, pos, _LENGTH[tag])
        if tag <= 0xC6:
            return _take(buf, pos, n)
        if tag <= 0xC9:
            code, pos = _struct(buf, pos, ">b")
            data, pos = _take(buf, pos, n)
            return Ext(code, data), pos
        if tag <= 0xDB:
            return _text(buf, pos, n)
        if tag <= 0xDD:
            return _array(buf, pos, n)
        return _map(buf, pos, n)
    raise Fail(f"invalid msgpack byte 0x{tag:02x}")


def _text(buf, pos, n):
    raw, pos = _take(buf, pos, n)
    return raw.decode("utf-8", "surrogateescape"), pos


def _array(buf, pos, n):
    out = []
    for _ in range(n):
        item, pos = unpack(buf, pos)
        out.append(item)
    return out, pos


def _map(buf, pos, n):
    out = {}
    for _ in range(n):
        key, pos = unpack(buf, pos)
        value, pos = unpack(buf, pos)
        out[key] = value
    return out, pos


def unpack_all(buf):
    pos, out = 0, []
    while pos < len(buf):
        try:
            obj, pos = unpack(buf, pos)
        except Incomplete:
            raise Fail(f"truncated msgpack at byte {pos} of {len(buf)}")
        out.append(obj)
    return out


# ---------------------------------------------------------------- nvim


class Nvim:
    """One nvim --embed process. Keeps every byte it wrote and every byte written to it, in order."""

    def __init__(self, args, headless=False):
        self.tmp = tempfile.TemporaryDirectory(prefix="golden-nvim-")
        home = Path(self.tmp.name)
        env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": os.environ.get("HOME", str(home)),
            "TMPDIR": str(home),
            "LANG": "en_US.UTF-8",
            "LC_ALL": "en_US.UTF-8",
            "NVIM_LOG_FILE": str(home / "nvim.log"),
        }
        for name in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"):
            env[name] = str(home / name.lower())
        self.stderr = open(home / "stderr", "w+b")
        argv = [NVIM, *NVIM_ARGS, *(["--headless"] if headless else []), *args]
        self.proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=self.stderr, cwd="/", env=env, bufsize=0)
        self.fd = self.proc.stdout.fileno()
        self.data = bytearray()
        self.sent = bytearray()
        self.parsed = 0
        self.msgs = []
        self.last_read = time.monotonic()
        self.next_id = 1

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def close(self):
        if self.proc.poll() is None:
            try:
                self.notify("nvim_command", "qa!")
                self.proc.wait(timeout=5)
            except (Fail, OSError, subprocess.TimeoutExpired):
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
        self.proc.stdin.close()
        self.proc.stdout.close()
        self.stderr.close()
        self.tmp.cleanup()

    def _send(self, msg):
        data = pack(msg)
        try:
            self.proc.stdin.write(data)
        except BrokenPipeError:
            raise Fail(f"nvim exited: {self._stderr()}")
        self.sent += data

    def request(self, method, *params):
        msgid = self.next_id
        self.next_id += 1
        self._send([0, msgid, method, list(params)])
        return msgid

    def notify(self, method, *params):
        self._send([2, method, list(params)])

    def _stderr(self):
        self.stderr.seek(0)
        return self.stderr.read().decode("utf-8", "replace").strip() or "(no stderr)"

    def _read(self, timeout):
        """Read what nvim wrote within timeout seconds. Returns False on timeout."""
        ready, _, _ = select.select([self.fd], [], [], max(0.0, timeout))
        if not ready:
            return False
        chunk = os.read(self.fd, 1 << 16)
        if not chunk:
            raise Fail(f"nvim exited: {self._stderr()}")
        self.data += chunk
        self.last_read = time.monotonic()
        while True:
            try:
                obj, end = unpack(self.data, self.parsed)
            except Incomplete:
                return True
            self.msgs.append(obj)
            self.parsed = end

    def wait_for(self, found, first, what, timeout=TIMEOUT):
        """Index into msgs of the first message at or after first that found accepts, waiting up to timeout."""
        deadline = time.monotonic() + timeout
        while True:
            for index in range(first, len(self.msgs)):
                if found(self.msgs[index]):
                    return index
            first = len(self.msgs)
            if not self._read(deadline - time.monotonic()) and time.monotonic() >= deadline:
                raise Fail(f"no {what} within {timeout}s")

    def wait_response(self, msgid):
        """Index into msgs of the response to msgid, waiting up to TIMEOUT."""
        index = self.wait_for(lambda m: m[0] == 1 and m[1] == msgid, 0, f"response to request {msgid}")
        _, _, error, _ = self.msgs[index]
        if error is not None:
            raise Fail(f"nvim returned an error: {error}")
        return index

    def wait_quiet(self, msgid):
        """Wait for the response to msgid, then until nvim writes nothing for QUIET seconds."""
        self.wait_response(msgid)
        deadline = time.monotonic() + TIMEOUT
        while True:
            quiet_at = self.last_read + QUIET
            now = time.monotonic()
            if now >= quiet_at and self.parsed == len(self.data):
                return
            if now >= deadline:
                raise Fail(f"nvim did not go quiet within {TIMEOUT}s")
            self._read(min(quiet_at, deadline) - now if now < quiet_at else 0.05)

    def call(self, method, *params, trailing=False):
        """Request with nothing else in flight. Any other message in between is an error, and so is
        anything nvim writes after the response unless trailing is set."""
        first = len(self.msgs)
        index = self.wait_response(self.request(method, *params))
        stray = self.msgs[first:index]
        if stray:
            raise Fail(f"nvim wrote {describe(stray)} while answering {method}; the step is not deterministic")
        if not trailing and (index != len(self.msgs) - 1 or self.parsed != len(self.data)):
            raise Fail(f"nvim wrote more after answering {method}; the step is not deterministic")
        return self.msgs[index][3]


def describe(msgs):
    names = []
    for m in msgs:
        if m[0] == 2 and m[1] == "redraw":
            names.append("redraw[" + ",".join(batch[0] for batch in m[2]) + "]")
        else:
            names.append(repr(m)[:80])
    return "; ".join(names)


# ---------------------------------------------------------------- replay


class Replay:
    """Applies redraw events as spec.md describes. Written apart from crates/core."""

    def __init__(self):
        self.cols = 0
        self.rows = 0
        self.cells = []
        self.cursor = (0, 0)
        self.hl = {}
        self.info = {}
        self.default_colors = None
        self.mode = None
        self.mode_idx = 0
        self.cursor_style_enabled = False
        self.mode_info = []
        self.cmdtype = ""
        self.options = {}
        self.title = ""

    def feed(self, data):
        for msg in unpack_all(data):
            if msg[0] == 2 and msg[1] == "neovim_gui_cmdtype":
                self.cmdtype = msg[2][0]
            if msg[0] != 2 or msg[1] != "redraw":
                continue
            for name, *calls in msg[2]:
                handler = getattr(self, "on_" + name, None)
                if handler is not None:
                    for args in calls:
                        handler(*args)

    def on_grid_resize(self, grid, width, height):
        self.cells = [
            [self.cells[r][c] if r < self.rows and c < self.cols else (" ", 0) for c in range(width)]
            for r in range(height)
        ]
        self.cols, self.rows = width, height

    def on_grid_clear(self, grid):
        self.cells = [[(" ", 0)] * self.cols for _ in range(self.rows)]

    def on_grid_line(self, grid, row, col, cells, wrap=None):
        hl = 0
        line = self.cells[row]
        for cell in cells:
            text = cell[0]
            if len(cell) > 1:
                hl = cell[1]
            for _ in range(cell[2] if len(cell) > 2 else 1):
                line[col] = (text, hl)
                col += 1

    def on_grid_scroll(self, grid, top, bot, left, right, rows, cols):
        if rows > 0:
            order = range(top, bot - rows)
        else:
            order = range(bot - 1, top - rows - 1, -1)
        for r in order:
            self.cells[r][left:right] = self.cells[r + rows][left:right]

    def on_grid_cursor_goto(self, grid, row, col):
        self.cursor = (row, col)

    def on_default_colors_set(self, fg, bg, sp, *cterm):
        self.default_colors = (fg, bg, sp)

    def on_hl_attr_define(self, hl_id, rgb_attr, cterm_attr, info):
        self.hl[hl_id] = rgb_attr
        self.info[hl_id] = info

    def on_mode_info_set(self, enabled, mode_info):
        self.cursor_style_enabled = enabled
        self.mode_info = mode_info

    def on_mode_change(self, mode, mode_idx):
        self.mode = mode
        self.mode_idx = mode_idx

    def on_option_set(self, name, value):
        if name in ("guifont", "linespace"):
            self.options[name] = value

    def on_set_title(self, title):
        self.title = title

    def mode_entry(self):
        """The mode_info entry that shapes the cursor, or None when the GUI picks the shape."""
        if not self.cursor_style_enabled or not 0 <= self.mode_idx < len(self.mode_info):
            return None
        return self.mode_info[self.mode_idx]

    def cursor_shape(self):
        """The probe form: "block", "horizontal N", or "vertical N"."""
        info = self.mode_entry() or {}
        shape = info.get("cursor_shape")
        if shape in ("horizontal", "vertical"):
            return f"{shape} {info['cell_percentage']}"
        return "block"

    def cursor_blend(self):
        """The probe form: the blend of the cursor's hl, or "none" when the cursor has no hl."""
        attr_id = (self.mode_entry() or {}).get("attr_id", 0)
        if attr_id == 0:
            return "none"
        return self.hl.get(attr_id, {}).get("blend", 0)

    def names(self, row, col):
        """The group names in the info of the cell's hl."""
        info = self.info.get(self.cells[row][col][1]) or []
        return [item.get("hi_name", "") for item in info if isinstance(item, dict)]

    def image(self, row, col):
        return IMAGE_NAME in self.names(row, col)

    def scale(self, row, col):
        """The probe form of the cell's scale marker: the scale times 100, "pad", or "none". An image
        marker leaves none."""
        if self.image(row, col):
            return "none"
        pad = False
        for name in self.names(row, col):
            if not name.startswith(SCALE_PREFIX):
                continue
            rest = name[len(SCALE_PREFIX):]
            if rest == "Pad":
                pad = True
            elif len(rest) == 3 and rest.isascii() and rest.isdigit() and int(rest) in SCALE_PERCENTS:
                return int(rest)
        return "pad" if pad else "none"

    def piece(self, row, col):
        """The probe form of what the cell's text names: [id, row, col, cols], or "none"."""
        text = self.cells[row][col][0]
        digits = [ord(c) - FIRST_MARK for c in text[1:]]
        if text[:1] != " " or len(digits) != 8 or not all(0 <= d < MARK_BASE for d in digits):
            return "none"
        numbers = [high * MARK_BASE + low for high, low in zip(digits[0::2], digits[1::2])]
        return numbers if numbers[2] < numbers[3] else "none"

    def row_text(self, r):
        return [text for text, _ in self.cells[r]]

    def attr(self, row, col, name):
        rgb = self.hl.get(self.cells[row][col][1], {})
        if name in COLOR_FIELDS:
            return rgb.get(name)
        return any(rgb.get(key, False) for key in FLAG_KEYS.get(name, (name,)))


# ---------------------------------------------------------------- record


ORACLE = """
local rows, cols = vim.o.lines, vim.o.columns
local grid = {}
for r = 1, rows do
  local line = {}
  for c = 1, cols do
    line[c] = vim.fn.screenstring(r, c)
  end
  grid[r] = line
end
-- In a floating window screenrow() and screencol() count from the float's own grid.
local row, col = vim.fn.screenrow() - 1, vim.fn.screencol() - 1
if vim.api.nvim_win_get_config(0).relative ~= '' then
  local pos = vim.fn.win_screenpos(0)
  row, col = row + pos[1] - 1, col + pos[2] - 1
end
return {
  lines = rows, columns = cols, grid = grid, row = row, col = col,
  mode = vim.api.nvim_get_mode().mode, cmdtype = vim.fn.getcmdtype(),
  guifont = vim.o.guifont, linespace = vim.o.linespace,
}
"""

# First character of nvim_get_mode().mode for each mode_change name.
MODE_LETTERS = {
    "normal": "n", "operator": "n", "visual": "vV\x16", "visual_select": "sS\x13",
    "insert": "i", "showmatch": "i", "replace": "R",
    "cmdline_normal": "c", "cmdline_insert": "c", "cmdline_replace": "c",
    "terminal": "t", "more": "r", "more_lastline": "r",
}
# During a :confirm query the last mode_change is cmdline_normal, and nvim_get_mode() gives "r?".
CONFIRM_MODES = ("cmdline_normal", "r?")


def image_reply(data):
    """The User autocmd NeovimGuiImage that answers a load (spec.md, nvim に送る要求)."""
    return ("nvim_exec_autocmds", ["User", {"pattern": "NeovimGuiImage", "data": data}])


# The method and params that each kind of step sends, from the value written in the step.
STEP_REQUESTS = {
    "input": lambda keys: ("nvim_input", [keys]),
    "command": lambda command: ("nvim_command", [command]),
    "lua": lambda code: ("nvim_exec_lua", [code, []]),
    "resize": lambda size: ("nvim_ui_try_resize", list(size)),
    "open": lambda paths: ("nvim_exec_lua", [OPEN.read_text(), [paths]]),
    "image_loaded": lambda r: image_reply({"id": r["id"], "width": float(r["width"]), "height": float(r["height"])}),
    "image_failed": lambda r: image_reply({"id": r["id"], "error": r["error"]}),
}
COLOR_FIELDS = ("foreground", "background", "special")
FLAG_FIELDS = ("bold", "italic", "underline", "undercurl", "strikethrough", "reverse", "dim", "conceal", "overline")
# The rgb_attr keys that a flag reads, where spec.md (core の公開 API) reads more than its own key.
# The group names that mark a scale: the prefix and 3 digits, or the prefix and Pad (spec.md, 倍率の印).
SCALE_PREFIX = "NeovimGuiScale"
SCALE_PERCENTS = set(range(50, 100)) | set(range(101, 201))
FLAG_KEYS = {"underline": ("underline", "underdouble", "underdotted", "underdashed"), "reverse": ("reverse", "standout")}
# The group name that marks an image cell. The cell's text is a space and 8 marks, two to a number
# in base 112 with the high digit first, and U+0300 + d is the digit d (spec.md, 画像の印).
IMAGE_NAME = "NeovimGuiImage"
FIRST_MARK = 0x300
MARK_BASE = 112
# The notifications that a plugin sends to the GUI's channel, and the ids they take (spec.md, 読み込み).
IMAGE_METHODS = ("neovim_gui_image_load", "neovim_gui_image_unload")
IMAGE_IDS = range(MARK_BASE * MARK_BASE)


def screen_text(cols, rows, cursor, mode, cmdtype, guifont, linespace, grid):
    head = [f"size {cols}x{rows}", f"cursor {cursor[0]} {cursor[1]}", f"mode {mode}", f"cmdtype {cmdtype}",
            f"guifont {guifont}", f"linespace {linespace}", "--"]
    return "\n".join(head + ["|" + "".join(row) + "|" for row in grid]) + "\n"


def step_request(step):
    kind = next(iter(step), None)
    if len(step) != 1 or kind not in STEP_REQUESTS:
        raise Fail(f"a step needs exactly one of {', '.join(STEP_REQUESTS)}: {step}")
    return STEP_REQUESTS[kind](step[kind])


def startup(nv, cols, rows):
    """Step 0: the requests the GUI sends at startup (spec.md, 起動の順序).

    nvim_ui_attach and the hook wait for nvim to go quiet, so the startup
    redraws and the answers always arrive in the same order. The other two
    wait for the answer only. Until the attach nvim writes nothing else.
    """
    # 7 x 14 points is the default font's cell at backing scale 2 (testing.md, scenario.toml).
    attributes = {"neovim_gui_scale": "1", "neovim_gui_image": "1", "neovim_gui_cell_width": "7",
                  "neovim_gui_cell_height": "14"}
    nv.wait_response(nv.request("nvim_set_client_info", "neovim-gui", {}, "msgpack-rpc", {}, attributes))
    options = {"ext_linegrid": True, "ext_hlstate": True, "rgb": True}
    nv.wait_quiet(nv.request("nvim_ui_attach", cols, rows, options))
    index = nv.wait_response(nv.request("nvim_get_api_info"))
    channel = nv.msgs[index][3][0]
    nv.wait_quiet(nv.request("nvim_exec_lua", CMDTYPE_HOOK.read_text(), [channel]))


def image_notification(msg):
    """The [[notification]] form of the load or unload that msg asks for, or None (spec.md, 読み込み)."""
    if msg[0] != 2 or msg[1] not in IMAGE_METHODS:
        return None
    params = msg[2]
    if not params or type(params[0]) is not int or params[0] not in IMAGE_IDS:
        return None
    if msg[1] == "neovim_gui_image_unload":
        return f"unload {params[0]}"
    if len(params) < 2 or not isinstance(params[1], str):
        return None
    return f"load {params[0]} {params[1]}"


def check_probe(probe, replay):
    """Hand-written probes must match what nvim sent. Returns a list of mismatches."""
    errors = []
    if "title" in probe and replay.title != probe["title"]:
        errors.append(f"title: probe {probe['title']!r}, nvim {replay.title!r}")
    if "cursor_shape" in probe and replay.cursor_shape() != probe["cursor_shape"]:
        errors.append(f"cursor_shape: probe {probe['cursor_shape']!r}, nvim {replay.cursor_shape()!r}")
    if "cursor_blend" in probe and replay.cursor_blend() != probe["cursor_blend"]:
        errors.append(f"cursor_blend: probe {probe['cursor_blend']!r}, nvim {replay.cursor_blend()!r}")
    for field in ("scale", "image", "piece"):
        if field in probe:
            got = getattr(replay, field)(probe["row"], probe["col"])
            if got != probe[field]:
                errors.append(f"{field} at {probe['row']},{probe['col']}: probe {probe[field]!r}, nvim {got!r}")
    if "default_colors" in probe and list(replay.default_colors or ()) != probe["default_colors"]:
        errors.append(f"default_colors: probe {probe['default_colors']}, nvim {replay.default_colors}")
    fields = [f for f in COLOR_FIELDS + FLAG_FIELDS if f in probe]
    if fields:
        row, col = probe["row"], probe["col"]
        for field in fields:
            want = probe[field]
            if field in COLOR_FIELDS and want == "none":
                want = None
            got = replay.attr(row, col, field)
            if got != want:
                errors.append(f"{field} at {row},{col}: probe {want!r}, nvim {got!r}")
    return errors


def record_scenario(name):
    """Run one scenario. Returns {file name: bytes}, or raises Fail."""
    sc = load_toml(REDRAW / name / "scenario.toml")
    cols, rows = sc["size"]
    steps = [("startup", [cols, rows])] + [step_request(s) for s in sc.get("step", [])]
    probes = sc.get("probe", [])
    notifications = [[] for _ in steps]
    for p in probes + sc.get("notification", []):
        if not 0 <= p["step"] < len(steps):
            raise Fail(f"probe or notification step {p['step']} does not exist")
    for n in sc.get("notification", []):
        notifications[n["step"]] += n["expect"]
    files = {}
    replay = Replay()
    with Nvim(sc.get("args", [])) as nv:
        start = 0
        for index, (method, params) in enumerate(steps):
            try:
                sent_start = len(nv.sent)
                if method == "startup":
                    startup(nv, *params)
                else:
                    nv.wait_quiet(nv.request(method, *params))
                data = bytes(nv.data[start:])
                sent = bytes(nv.sent[sent_start:])
                oracle = nv.call("nvim_exec_lua", ORACLE, [], trailing=True)
                # In a :confirm query nvim draws the cmdline again after it answers any request. The
                # answer follows this step's bytes, and what nvim writes after the answer starts the
                # next step, whichever read it arrives in.
                _, start = unpack(nv.data, start + len(data))
                replay.feed(data)
                errors = compare(replay, oracle)
                read = [n for n in map(image_notification, unpack_all(data)) if n is not None]
                if read != notifications[index]:
                    errors.append(f"notifications: scenario {notifications[index]}, nvim {read}")
                for i, probe in enumerate(probes):
                    if probe["step"] == index:
                        errors += [f"probe {i}: {e}" for e in check_probe(probe, replay)]
                if errors:
                    raise Fail("replay disagrees with nvim:\n  " + "\n  ".join(errors))
            except Fail as e:
                raise Fail(f"step {index:02}: {e}")
            cursor = replay.cursor if replay.mode.startswith("cmdline_") else (oracle["row"], oracle["col"])
            files[f"{index:02}.msgpack"] = data
            files[f"{index:02}.sent.msgpack"] = sent
            files[f"{index:02}.screen"] = screen_text(
                oracle["columns"], oracle["lines"], cursor, replay.mode, oracle["cmdtype"],
                oracle["guifont"], oracle["linespace"], oracle["grid"]).encode()
    return files


def compare(replay, oracle):
    errors = []
    size = (oracle["columns"], oracle["lines"])
    if (replay.cols, replay.rows) != size:
        return [f"size: replay {replay.cols}x{replay.rows}, nvim {size[0]}x{size[1]}"]
    for r in range(replay.rows):
        got, want = replay.row_text(r), oracle["grid"][r]
        if got != want:
            col = next(c for c in range(replay.cols) if got[c] != want[c])
            errors.append(f"row {r} col {col}: replay {got[col]!r}, nvim {want[col]!r}")
    if replay.mode not in MODE_LETTERS:
        return errors + [f"mode_change {replay.mode!r} is missing or not in MODE_LETTERS"]
    if oracle["mode"][:1] not in MODE_LETTERS[replay.mode] and (replay.mode, oracle["mode"]) != CONFIRM_MODES:
        errors.append(f"mode: replay {replay.mode!r}, nvim_get_mode {oracle['mode']!r}")
    if not replay.mode.startswith("cmdline_") and replay.cursor != (oracle["row"], oracle["col"]):
        errors.append(f"cursor: replay {replay.cursor}, nvim {(oracle['row'], oracle['col'])}")
    if replay.cmdtype != oracle["cmdtype"]:
        errors.append(f"cmdtype: replay {replay.cmdtype!r}, getcmdtype() {oracle['cmdtype']!r}")
    for option in ("guifont", "linespace"):
        if replay.options.get(option) != oracle[option]:
            errors.append(f"{option}: replay {replay.options.get(option)!r}, nvim {oracle[option]!r}")
    return errors


# ---------------------------------------------------------------- key and text oracles

# nvim_input runs in the same Lua call as getcharstr, so nothing else can read the keys first.
# The peeks pass simplify = false too: a plain getchar(1) simplifies the typeahead in place.
KEY_ORACLE = """
local keep = { simplify = false }
vim.api.nvim_input(...)
if vim.fn.getchar(1, keep) == 0 then
  return { vim.NIL, {} }
end
local got = vim.fn.keytrans(vim.fn.getcharstr(-1, keep))
local rest = {}
while vim.fn.getchar(1, keep) ~= 0 do
  rest[#rest + 1] = vim.fn.keytrans(vim.fn.getcharstr(-1, keep))
end
return { got, rest }
"""

# <F35> arrives after the text in the same typeahead, so the mapping sees the finished line.
TEXT_SETUP = """
vim.keymap.set('i', '<F35>', function()
  vim.rpcnotify(0, 'golden_text', vim.api.nvim_get_current_line())
end)
"""


def check_key(nv, key):
    try:
        got, rest = nv.call("nvim_exec_lua", KEY_ORACLE, [key])
    except Fail as e:
        return f"{key!r}: {e}"
    if got is None:
        return f"{key!r}: nvim_input produced no key"
    if got != key or rest:
        return f"{key!r}: keytrans gives {got!r}" + (f", then {rest}" if rest else "")
    return None


def check_text(expect, original):
    """Type expect in insert mode on an empty buffer. The line must equal original."""
    with Nvim([], headless=True) as nv:
        nv.call("nvim_exec_lua", TEXT_SETUP, [])
        first = len(nv.msgs)
        for keys in ("i", expect, "<F35>"):
            nv.request("nvim_input", keys)
        try:
            index = nv.wait_for(lambda m: m[0] == 2 and m[1] == "golden_text", first, "golden_text notification")
        except Fail as e:
            return f"{expect!r}: {e}"
        line = nv.msgs[index][2][0]
    if line != original:
        return f"{expect!r}: insert mode gives {line!r}, want {original!r}"
    return None


def key_expectations():
    keys = load_toml(GOLDEN / "keys.toml")
    found = [(f"keys.toml {k['name']}", k["expect"]) for k in keys.get("key", []) if "expect" in k]
    cases = load_toml(GOLDEN / "input.toml")
    for case in cases.get("case", []):
        for step in case.get("step", []):
            for effect in step.get("expect", []):
                if "send_key" in effect:
                    found.append((f"input.toml {case['name']}", effect["send_key"]))
    texts = [(f"keys.toml {t['name']}", t["input"], t["expect"]) for t in keys.get("text", [])]
    return found, texts


# ---------------------------------------------------------------- commands


def scenario_names():
    return sorted(p.name for p in REDRAW.iterdir() if (p / "scenario.toml").is_file())


def nvim_version():
    out = subprocess.run([NVIM, *CLEAN, "--version"], capture_output=True, text=True, check=True).stdout
    return out.splitlines()[0].strip()


def write_scenario(directory, files):
    directory.mkdir(parents=True, exist_ok=True)
    for old in directory.glob("[0-9][0-9].*"):
        old.unlink()
    for name, data in files.items():
        (directory / name).write_bytes(data)


def record_all(names):
    recorded, errors = {}, []
    for name in names:
        try:
            recorded[name] = record_scenario(name)
        except Fail as e:
            errors.append(f"{name}: {e}")
    return recorded, errors


def cmd_record(names):
    known = scenario_names()
    unknown = [n for n in names if n not in known]
    if unknown:
        raise Fail(f"no scenario.toml for {', '.join(unknown)}")
    recorded, errors = record_all(names or known)
    if errors:
        raise Fail("nothing written:\n" + "\n".join(errors))
    for name, files in recorded.items():
        write_scenario(REDRAW / name, files)
        steps = sum(file.endswith(".screen") for file in files)
        print(f"recorded {name}: {steps} steps")
    (GOLDEN / "NVIM_VERSION").write_text(nvim_version() + "\n")


def diff_files(name, fresh, committed):
    errors = []
    old = {p.name for p in committed.glob("[0-9][0-9].*")}
    new = {p.name for p in fresh.glob("[0-9][0-9].*")}
    for missing in sorted(new - old):
        errors.append(f"{name}/{missing}: not committed")
    for extra in sorted(old - new):
        errors.append(f"{name}/{extra}: committed but no longer recorded")
    for file in sorted(old & new):
        a, b = (committed / file).read_bytes(), (fresh / file).read_bytes()
        if a == b:
            continue
        if file.endswith(".screen"):
            pairs = zip(a.decode().splitlines(), b.decode().splitlines())
            line = next((i for i, (x, y) in enumerate(pairs) if x != y), None)
            where = f"line {line + 1}" if line is not None else "length"
        else:
            where = f"byte {next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))}"
        errors.append(f"{name}/{file}: differs at {where}")
    return errors


def cmd_check():
    errors = []
    version = nvim_version()
    version_file = GOLDEN / "NVIM_VERSION"
    committed = version_file.read_text().strip() if version_file.exists() else "(missing)"
    if committed != version:
        errors.append(f"NVIM_VERSION is {committed!r} but nvim is {version!r}")

    names = scenario_names()
    recorded, record_errors = record_all(names)
    errors += record_errors
    keep = tempfile.mkdtemp(prefix="golden-check-")
    redraw_errors = []
    for name, files in recorded.items():
        write_scenario(Path(keep) / name, files)
        redraw_errors += diff_files(name, Path(keep) / name, REDRAW / name)
    errors += redraw_errors
    if redraw_errors or record_errors:
        errors.append(f"fresh recordings kept in {keep}")
    else:
        shutil.rmtree(keep)
    print(f"redraw: {len(recorded)}/{len(names)} scenarios recorded, {len(redraw_errors)} file differences")

    keys, texts = key_expectations()
    with Nvim([], headless=True) as nv:
        key_errors = [f"{where}: {e}" for where, key in keys if (e := check_key(nv, key))]
    print(f"keys: {len(keys) - len(key_errors)}/{len(keys)} key strings round-trip through nvim")
    text_errors = [f"{where}: {e}" for where, original, expect in texts if (e := check_text(expect, original))]
    print(f"text: {len(texts) - len(text_errors)}/{len(texts)} texts insert as the original")
    errors += key_errors + text_errors

    if errors:
        raise Fail("check failed:\n" + "\n".join(errors))
    print(f"check passed ({version})")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    record = sub.add_parser("record", help="record scenarios into golden/redraw")
    record.add_argument("scenario", nargs="*")
    sub.add_parser("check", help="re-record and verify every fixture with nvim")
    args = parser.parse_args()
    try:
        if args.command == "record":
            cmd_record(args.scenario)
        else:
            cmd_check()
    except Fail as e:
        sys.stdout.flush()
        print(f"golden.py {args.command}: {e}", file=sys.stderr)
        return 1
    except Exception as e:
        sys.stdout.flush()
        print(f"golden.py {args.command}: {type(e).__name__}: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
