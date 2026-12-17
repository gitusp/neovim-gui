# テスト

この文書は、ゴールデンテストの形式、期待値の決め方、実行方法、`crates/app` の接続テストと AppKit テスト、手動で確認する項目を定める。

## 方針

- ゴールデンテストは `crates/core` の公開 API だけを使う。API は [spec.md の core の公開 API](spec.md#core-の公開-api) にある。
- 期待値は、テスト対象のコードから作らない。nvim 自身に聞くか、要件から手で書く。
- 期待値を nvim に聞けるものは、生成ツールが nvim で確かめてから書き出す。
- 各ケースには、確かめる要件の ID を付ける。

## ファイルの配置

```
golden/
	NVIM_VERSION
	redraw/<scenario>/scenario.toml
	redraw/<scenario>/NN.msgpack
	redraw/<scenario>/NN.sent.msgpack
	redraw/<scenario>/NN.screen
	keys.toml
	input.toml
	guifont.toml
	layout.toml
	scale.toml
	image.toml
	mouse.toml
crates/core/tests/golden.rs
tools/golden/golden.py
```

`scenario.toml`、`keys.toml`、`input.toml`、`guifont.toml`、`layout.toml`、`scale.toml`、`image.toml`、`mouse.toml` は手で書く。`NN.msgpack`、`NN.sent.msgpack`、`NN.screen`、`NVIM_VERSION` は `tools/golden/golden.py` が生成する。

## 実行する

ゴールデンテストを実行するには、次のコマンドを使う。

```sh
cargo test -p neovim-gui-core --test golden
```

テストは種類ごとに、通ったケースの数と失敗したケースの差分を表示する。

生成した期待値を nvim で検証し直すには、次のコマンドを使う。

```sh
python3 tools/golden/golden.py check
```

`check` は次の 3 つを確かめ、どれかが失敗すると 0 以外で終わる。

1. すべてのシナリオを一時ディレクトリに記録し直し、コミット済みのファイルとバイト単位で一致する。
2. `keys.toml` の `expect` と `[[text]]`、`input.toml` の `send_key` が、nvim で確かめた結果と一致する。
3. 記録に使った nvim のバージョンが `golden/NVIM_VERSION` と一致する。

nvim を更新した後やシナリオを追加した後は、次のコマンドで記録し直す。

```sh
python3 tools/golden/golden.py record
```

`golden.py` は Python の標準ライブラリだけを使う。

## redraw のゴールデン

### scenario.toml

1 つのシナリオは、nvim を起動して attach し、手順を順に実行する。

```toml
description = "日本語と絵文字の行"
requirements = ["R2.4", "R4.2"]
size = [40, 8]
args = ["--cmd", "set guifont=PlemolJP\\ Console\\ NF\\ Medium:h12"]

[[step]]
input = "iaあb😀c<Esc>"

[[step]]
command = "hi Test guifg=#ff0000 gui=bold | call matchadd('Test', 'a')"

[[step]]
resize = [30, 6]

[[probe]]
step = 2
row = 0
col = 0
foreground = 0xff0000
bold = true
```

- nvim は `nvim --embed --clean -n -i NONE --cmd "set shell=/bin/sh shortmess+=I"` と `args` で起動する。
- 手順 0 は GUI の起動と同じ要求を送る。`nvim_set_client_info` でチャンネルの種類を `msgpack-rpc` にして `attributes` に 4 つのキーを入れ、`size` の大きさで `nvim_ui_attach` を `ext_hlstate` 付きで送り、`nvim_get_api_info` でチャンネル番号を得て、`crates/core/src/cmdtype_hook.lua` を `nvim_exec_lua` で入れる。フックの Lua はこのファイルだけに置き、Rust と `golden.py` の両方がこのファイルを読む。`crates/core/src/open.lua` も同じである。
- 手順 0 の `attributes` は、`neovim_gui_scale = "2"`、`neovim_gui_image = "1"`、`neovim_gui_cell_width = "7"`、`neovim_gui_cell_height = "14"` である。7 × 14 ポイントは、既定のフォントの、表示倍率 2 のセルの大きさである ([D58](decisions.md#d58-画像は自然な大きさを超えずにmipmap-から描く))。
- 手順 0 の `version` は `{commit = "golden"}` である。`.app` の GUI と同じく、`commit` を持つ形で送る ([GUI のビルド](spec.md#gui-のビルド-r110))。
- 手順の種類は `input` (`nvim_input`)、`command` (`nvim_command`)、`lua` (`nvim_exec_lua`)、`resize` (`nvim_ui_try_resize`)、`open`、`drop`、`mouse`、`image_loaded`、`image_failed` のどれか 1 つである。`open` と `drop` にはパスの配列を書く。`golden.py` は、`crates/core/src/open.lua` を、`open` なら `"NeovimGuiOpen"` とその配列、`drop` なら `"NeovimGuiDrop"` とその配列を引数にして、`nvim_exec_lua` で送る。手順の番号は、起動が 0、最初の `[[step]]` が 1 である。
- `mouse` には `{ button = "left", action = "press", modifier = "S-D-", row = 2, col = 3 }` の形の表を書く。`golden.py` は、`nvim_input_mouse(button, action, modifier, 0, row, col)` で送る。値は、[core の公開 API](spec.md#core-の公開-api) の `Request::Mouse` の表にある文字列だけを使う。
- `image_loaded` には `{ id = 0, width = 280.5, height = 168.0 }` の形の表を、`image_failed` には `{ id = 0, error = "…" }` の形の表を書く。`golden.py` は、どちらも [nvim に送る要求](spec.md#nvim-に送る要求-r21) の表の `nvim_exec_autocmds` で送る。`width` と `height` は小数として送る。
- nvim は、作業ディレクトリを `/`、`LANG` と `LC_ALL` を `en_US.UTF-8`、XDG のディレクトリと `NVIM_LOG_FILE` を一時ディレクトリにして動かす。
- 手順は、要求への返事が届き、その後 nvim が 200 ms 何も書かなくなったら終わる。手順 0 は、`nvim_ui_attach` と `nvim_exec_lua` のそれぞれでこれを待つ。`nvim_set_client_info` と `nvim_get_api_info` では返事だけを待つ。`nvim_ui_attach` が届くまで、nvim は要求への返事のほかに何も書かない。nvim 0.12.6 を、各シナリオの起動引数で 3 回ずつ、合わせて 33 回起動して確かめた。`nvim_set_client_info` の返事の後、attach せずに 1 秒待つと、nvim が書いたバイトは 33 回とも 0 だった。全シナリオを 5 回記録したとき、要求から最初の出力までは最大 30.3 ms、手順の中の出力の間隔は最大 18.6 ms だった。200 ms はその 6 倍以上である。
- `probe` は、その手順の後の状態について、期待値を要件から手で書いたものである。書いた項目だけを比べる。
	- `foreground`、`background`、`special` は色の整数か、色が指定されていないことを表す `"none"` を書く。`bold`、`italic`、`underline`、`undercurl`、`strikethrough`、`reverse`、`dim`、`conceal`、`overline` は真偽値を書く。これらは `Ui::hl(row, col)` と比べるので、`row` と `col` が必要である。
	- `default_colors = [fg, bg, sp]` は `Ui::default_colors` と比べる。
	- `title` は `Ui::title` と比べる。
	- `cursor_shape` は `"block"`、`"horizontal N"`、`"vertical N"` のどれかを書き、`Ui::cursor_shape` と比べる。`N` は `cell_percentage` である。
	- `cursor_blend` は `Ui::cursor_hl` の `blend` の整数を書く。`Ui::cursor_hl` が `None` なら `"none"` を書く。
	- `scale` は、`Ui::hl(row, col)` の [倍率の印](spec.md#倍率の印-r91) を書く。拡大と縮小なら倍率の 100 倍の整数、空きなら `"pad"`、印がなければ `"none"` である。
	- `image` は真偽値を書き、`Ui::hl(row, col)` の [画像の印](spec.md#画像の印-r105-r106) と比べる。
	- `piece` は、`Ui::cell(row, col)` の文字列を `image::piece` で読んだ結果を書く。読めれば `Piece` の `id`、`row`、`col`、`cols` の順の整数の配列、`None` なら `"none"` である。
	- `mouse` と `mousemoveevent` は真偽値を書き、`Ui::mouse` と `Ui::mousemoveevent` と比べる。
	- `url` は、`Ui::hl(row, col)` の `url` の文字列か、`url` がないことを表す `"none"` を書く。
	- `golden.py` は、記録したバイト列を再生した結果が probe と一致することも確かめる。再生器も、[spec.md の core の公開 API](spec.md#core-の公開-api) の規則で属性を読む。たとえば `underdouble` は `underline` として読む。`hl_attr_define` の `info` からは、倍率の印と画像の印を読む。セルの文字列は、[画像の印](spec.md#画像の印-r105-r106) の規則で読む。
- `[[notification]]` は、その手順の `NN.msgpack` の各メッセージを `image::notification` で読んだ結果を、届いた順に書く。`None` になるメッセージは書かない。`expect` の要素は、`"load ID PATH"` か `"unload ID"` の文字列である。`[[notification]]` のない手順では、結果は空でなければならない。`golden.py` も、記録したバイト列を自分の読み手で読み、`expect` と一致することを確かめる。

```toml
[[notification]]
step = 2
expect = ["load 0 /a.png", "unload 12543"]
```

- R2.1 で `ext_hlstate` を足すと、手順 0 の `nvim_ui_attach` の引数と、nvim が送る `hl_attr_define` の `info` が変わる。R9.10 で `attributes` を足すと、手順 0 の `nvim_set_client_info` の引数が変わる。そのため、すべてのシナリオを記録し直す。CLAUDE.md の「シナリオを変えたとき」に当たる。R10.1 の属性を足したときも、手順 0 の引数が変わったので、同じく記録し直した。R1.10 で `version` を埋めたときも、同じである。
- `Open` の引数に pattern を足したので、`open` のシナリオの `NN.sent.msgpack` は変わる。`open` のシナリオは記録し直す。CLAUDE.md の「シナリオを変えたとき」に当たる。
- `terminal` のシナリオは `laststatus=0` にする。statusline にプロセスの番号が出て、記録のたびに変わるからである。
- `:confirm` の問い合わせの間、nvim は要求を処理するたびに cmdline を描き直し、問い合わせの文を消す。期待値の問い合わせも要求なので、その描き直しは次の手順の `NN.msgpack` の先頭に入る。描き直しが返事と同じ読み取りで届くか、後の読み取りで届くかは、実行ごとに変わる。どちらでも同じ手順に入るので、記録は変わらない。nvim 0.12.6、40x8、`cmdheight=3` で測った。要求を送った 140 回 (期待値の問い合わせで 60 回、`return 1` だけの Lua で 80 回) のすべてで描き直しが届いた。要求を送らなかった 20 回では、0.5 秒待っても届かなかった。
- `confirm` のシナリオは `cmdheight=3` にする。問い合わせが cmdline の行に収まらないと、メッセージの上に区切りの行が出る。`screenstring()` はその行を返さず、下のウィンドウの `~` を返す。nvim 0.12.6 で、`cmdheight=1` のときに 1 回確かめた。

### NN.msgpack と NN.screen

`NN.msgpack` は、手順 NN を始めてから nvim が静かになるまでに、nvim が stdout に書いたバイト列そのものである。要求への返事も含む。前の手順の期待値の問い合わせに nvim が返事をした後に書いたバイト列も、この手順に含む。テストは手順 0 から順にこのバイト列を `rpc::Decoder` に渡し、出てきたメッセージを `Ui::handle` に渡す。各手順の後に `NN.screen` と比べる。テストは同じバイト列を、1 バイトずつ、7 バイトずつ、全部まとめての 3 通りに分けて渡す。

`NN.screen` の形式を示す。

```
size 40x8
cursor 0 6
mode normal
cmdtype 
guifont SF Mono,Menlo,Monaco,Courier New,monospace
linespace 0
--
|aあb😀c                                 |
|~                                       |
```

- `--` の後の各行は、grid の 1 行である。各セルの文字列を左から順につなげ、`|` で囲む。全角文字の右半分は空文字列なので、何も足されない。
- `cursor` の行と列は 0 から数える。
- すべての行は改行で終わる。値が空の項目は、名前の後の空白を残す。例は `cmdtype ` である。

### NN.sent.msgpack

`NN.sent.msgpack` は、手順 NN のために `golden.py` が nvim の stdin に書いたバイト列そのものである。期待値を問い合わせる要求は含まない。手順 0 は 4 つの要求を、ほかの手順は 1 つの要求を含む。

テストの `requests` は、GUI が同じ場面で作る要求が、このバイト列と一致することを確かめる (R2.1)。期待値は `golden.py` の packer が作り、nvim が受け付けたバイト列なので、テスト対象のコードからは作っていない。

- テストは `NN.sent.msgpack` を `rpc::Decoder` で読み、各要求の msgid を取り出す。`golden.py` は期待値の問い合わせにも msgid を使うので、msgid は手順の番号からは決まらない。
- 手順 0 では、`SetClientInfo`、`UiAttach`、`GetApiInfo`、`InstallCmdtypeHook` を `rpc::encode` で作り、つなげたものと比べる。`SetClientInfo` のセルの大きさは 7 × 14 で、`commit` は `"golden"` である。`UiAttach` の大きさは `scenario.toml` の `size` である。チャンネル番号は、`00.msgpack` の中の `GetApiInfo` への返事から取る。GUI の起動と同じ手順で取るので、返事の扱いも確かめられる。
- `input`、`command`、`resize`、`open`、`drop`、`mouse`、`image_loaded`、`image_failed` の手順では、`Input`、`Command`、`TryResize`、`Open`、`Drop`、`Mouse`、`ImageLoaded`、`ImageFailed` を作って比べる。`mouse` の手順の `modifier` は、`M-`、`C-`、`S-`、`D-` を読んで `Mods` にする。
- `lua` の手順は比べない。GUI は任意の Lua を送らないからである。

### 期待値の出どころ

`golden.py` は、手順の後に nvim が静かになってから、nvim 自身に画面を問い合わせる。

| 項目 | 出どころ |
|---|---|
| grid の各行 | `screenstring(row, col)` を全セルについて呼ぶ |
| `size` | `&columns` と `&lines` |
| `cursor` | `screenrow()` と `screencol()`。フローティングウィンドウの中では、その値に `win_screenpos(0)` の位置を足す。cmdline のモードでは `screenrow()` がウィンドウのカーソルを返すので、記録したバイト列を再生した値を使う |
| `mode` | 記録したバイト列の最後の `mode_change`。`nvim_get_mode()` の 1 文字目と矛盾しないことを確かめる。`:confirm` の問い合わせの間は、`mode_change` が `cmdline_normal` で、`nvim_get_mode()` が `r?` になる。この組み合わせも矛盾しないとみなす |
| `cmdtype` | `getcmdtype()`。cmdline の外では空文字列になる |
| `guifont`、`linespace` | `&guifont` と `&linespace` |

`golden.py` は Python で書いた小さな再生器を持つ。記録したバイト列を再生した結果が、nvim に問い合わせた結果と一致しない場合、ファイルを書き出さずに失敗する。再生器はテスト対象のコードとは別に書く。

### シナリオの一覧

| シナリオ | 確かめること | 要件 |
|---|---|---|
| `basic` | 文字の入力と、空行の `~` | R2.2, R2.4 |
| `scroll` | 100 行のバッファでの `G`、`gg`、`<C-d>`、`<C-u>`、`<C-e>`。`grid_scroll` を通す | R2.4 |
| `wide` | 日本語と絵文字の行。全角の右半分のセル | R4.2 |
| `resize` | `nvim_ui_try_resize` で大きさを 2 回変える | R2.4, R6.1 |
| `cmdline` | `:`、`/`、`?`、`input()`、`:` の中の `<C-r>=` で、cmdline の種類が変わる。`/` で日本語を検索する。cmdline のカーソル | R2.4, R3.1, R3.13 |
| `float` | 枠付きのフローティングウィンドウ。grid 1 に合成される | R2.4 |
| `highlight` | 色と属性を `probe` で確かめる。既定の色も確かめる | R4.4 |
| `underlines` | `underdouble`、`underdotted`、`underdashed` のセルは、`underline` が true で、`undercurl` が false になる。3 つの種類を同時に渡した hl も同じである | R4.4 |
| `standout` | `standout` のセルは `reverse` が true になる。`reverse` と同時でも true である | R4.4 |
| `conceal` | extmark の hl に `conceal` を付けると、そのセルの `conceal` が true になる。`nvim_set_hl` で hl を空にすると false に戻る | R4.4 |
| `overline` | `overline` のセルは `overline` が true で、ほかのセルは false である | R4.4 |
| `cursor_blend` | `guicursor` の hl の `blend` を `cursor_blend` で確かめる。oil.nvim と同じ `blend` が 100 の hl、`blend` が 50 の hl、`blend` のない hl、既定の `guicursor` の 4 つである | R4.12 |
| `guifont` | 起動中に設定した `guifont` と `linespace` | R5.1, R5.2 |
| `terminal` | `:terminal cat` で terminal モードに入る | R2.4, R3.1 |
| `title` | `set title titlestring=…` で `set_title` を通す | R6.3 |
| `confirm` | 変更のあるバッファで `:confirm qa` を実行すると、問い合わせの種類が `-` になる。`c` で取り消す | R3.1, R3.13, R6.4 |
| `scale_marker` | `lua` の手順で、`{bold = true}` の `NeovimGuiScale175`、`NeovimGuiScale085`、`NeovimGuiScalePad` を定義し、extmark で印を付ける。`scale` は 175、85、`"pad"` になる。`NeovimGuiScale049`、`NeovimGuiScale100`、`NeovimGuiScale201`、`NeovimGuiScale85`、`NeovimGuiScale1750` は `"none"` になる。link の `NeovimGuiScale150` と、属性のない `NeovimGuiScale125` も `"none"` になる。Visual で選んでも、`scale` は 175 のままである | R2.1, R9.1, R9.11 |
| `client_info` | `lua` の手順で、`nvim_list_uis()` の各 UI の `chan` から、`client.attributes` の `neovim_gui_scale`、`neovim_gui_image`、`neovim_gui_cell_width`、`neovim_gui_cell_height` と、`client.version.commit` を読み、バッファの行にする。行は `2`、`1`、`7`、`14`、`golden` になる | R1.10, R9.10, R10.1 |
| `open` | `NeovimGuiOpen` の autocmd がないとき、画面は変わらない。autocmd を定義した後は、`'`、`"`、`$(…)`、`\|`、`%`、`#`、`*`、日本語、空白を含むパスが、変わらずに `data.paths` に届く。autocmd は届いたパスをバッファの行にする | R8.2, R8.4 |
| `drop` | `NeovimGuiDrop` の autocmd がないとき、`drop` で画面は変わらない。`NeovimGuiOpen` と `NeovimGuiDrop` の autocmd を定義した後は、`drop` のパスは `NeovimGuiDrop` の autocmd にだけ届き、`open` のパスは `NeovimGuiOpen` の autocmd にだけ届く。各 autocmd は、自分の pattern と届いたパスをバッファの行にする。パスには、`open` と同じ文字を含める | R8.4, R8.5 |
| `mouse` | 起動の後は、`mouse` が true、`mousemoveevent` が false である。100 行のバッファで、左ボタンの `press` と `release` でカーソルが動く。`wheel` の `down` で画面がスクロールする。`<S-D-LeftMouse>` に対応付けた Lua が、`S-D-` のクリックでバッファの行を書き換える。`:` の cmdline では `mouse` が false になり、`<Esc>` で true に戻る。`mouse=` で false になる。`mousemoveevent` を on にすると true になり、`<MouseMove>` に対応付けた Lua が `move` で動く | R11.1, R11.2, R11.4, R11.6 |
| `link` | `lua` の手順で、`url` が `https://example.com/osc` の extmark を置く。extmark のセルの `url` は、そのリンク先になる。次の手順で、`:terminal` の `printf` が、同じリンク先の OSC 8 のリンクを前後の文字と 1 行に出す。リンクの文字のセルの `url` はリンク先になり、前後の文字のセルは `"none"` になる。extmark を先に置くのは、記録を毎回同じにするためである ([D69](decisions.md#golden-の-link-シナリオはurl-の-hl-を先に作る)) | R11.9 |
| `image_marker` | `lua` の手順で、`{bold = true}` の `NeovimGuiImage` を定義し、spec.md の Lua の `cell` で作った文字列を `virt_lines` に置く。印の付いたセルは、`image` が true、`scale` が `"none"` で、`piece` が文字列の 4 つの数になる。各数が 12543 のセルも読める。`NeovimGuiScale175` と `NeovimGuiImage` の両方を付けたセルも、`scale` は `"none"` になる。`NeovimGuiImageX` のセルは、`image` が false になる。結合文字が 7 つのセルと、c が C と等しいセルは、`piece` が `"none"` になる。`NeovimGuiImage` を link にすると、`image` は false になり、両方を付けたセルの `scale` は 175 になる。属性のない `NeovimGuiImage` でも、`image` は false になる | R10.5, R10.6, R10.10 |
| `image_notify` | `NeovimGuiImage` の autocmd がないとき、`image_loaded` で画面は変わらない。autocmd を定義した後は、`image_loaded` と `image_failed` の `data` が、autocmd の書くバッファの行になる。`lua` の手順で、GUI のチャンネルに load と unload の通知を送る。`[[notification]]` は、`id` が 0 と 12543 の通知、相対パスの load、後ろに余分な引数のある通知を含む。範囲の外の `id`、整数でない `id`、文字列でない `path`、引数の足りない通知は、`None` になる | R10.3, R10.4 |

## 表で書くゴールデン

### keys.toml

生のキーの変換と、確定した文字列の記法を確かめる。

```toml
[[key]]
name = "Ctrl と英字は大文字にする"
req = ["R3.3"]
keycode = 0x00
chars = "\u0001"
chars_ignoring_mods = "a"
mods = ["ctrl"]
expect = "<C-A>"

[[key]]
name = "Shift キーだけでは何も送らない"
req = ["R3.3"]
keycode = 0x38
chars = ""
chars_ignoring_mods = ""
mods = ["shift"]
expect_none = true

[[text]]
name = "確定した文字列の < だけを置き換える"
req = ["R3.5"]
input = "a<b|c"
expect = "a<lt>b|c"
```

`golden.py check` は `expect` の値を nvim で確かめる。`nvim_input` で送り、`getcharstr(-1, {simplify = false})` で受け取り、`keytrans()` した結果が `expect` と一致し、先読みが残っていなければ正しい。`[[text]]` の `expect` は、insert モードで送った結果の行が `input` と一致すれば正しい。

キーは、GUI と同じく、nvim が入力を待つ間に送る。

- nvim 0.13.0 は、入力を待っていない間に `nvim_input` で届いた CTRL-C を、割り込みにする。そのキーは先読みに残らない (`src/nvim/os/input.c` の `process_ctrl_c`)。`nvim_input` と `getcharstr` を 1 つの Lua の呼び出しで動かすと、`<C-C>` は何も受け取れない。
- `golden.py` は、terminal モードで、`<F35>` と `<F35><F34>` の 2 つの対応付けを定義する。`timeout` は切る。`<F35>` を送ると、nvim は残りのキーを待つ。`nvim_get_mode` が `{mode = "t", blocking = true}` を返すことを確かめてから、キーを送る。キーが来ると `<F35>` の対応付けが動き、その中の `getcharstr` がキーを受け取る。
- terminal モードを使うのは、nvim が先読みの修飾を文字にまとめない、ただ 1 つのモードだからである。ほかのモードでは、対応付けを探す間に `<C-I>` が `<Tab>` に、`<C-Bslash>` が `<C-\>` になる。
- nvim 0.13.0 で、165 件の `expect` をこの方法と前の方法で確かめた (各 1 回)。結果が違ったのは `<C-C>` の 2 件だけで、この方法では一致した。

最低限、次のキーを含める。

- 修飾なしの英字、数字、記号、`<`、空白。
- Shift だけの英字と記号。
- Ctrl と英字、Ctrl と Shift と英字、Ctrl と記号、Ctrl と Shift と記号。
- `C-i`、`C-m`、`C-[`、`C-j`。
- Option と英字。Option で `characters` が別の文字になる場合も含める。
- Cmd と英字、Cmd と Shift と英字、Cmd と `=`、Cmd と `-`。
- 4 つの修飾をすべて押した英字。
- spec.md の表にあるすべての特殊キーと F1 から F20。修飾付きの特殊キーも含める。
- 特殊キーの表になく、U+F700 から U+F8FF の文字を持つキー。修飾なしと修飾付きの両方を含める。
- 修飾付きの `<`。
- 修飾キーだけのイベント。

### input.toml

キーの経路と IME の扱いを確かめる。

```toml
[[route]]
req = ["R3.1"]
mode = "cmdline_normal"
cmdtype = "/"
mods = ["ctrl"]
expect = "ime"

[[case]]
name = "かなモードの l は何も送らない"
req = ["R3.4"]
source = "macSKK #119"

[[case.step]]
mode = "insert"
expect = []

[[case.step]]
key = { keycode = 0x25, chars = "l", chars_ignoring_mods = "l" }
route = "ime"
ime = []
expect = []
```

- `[[route]]` は `route(mode, cmdtype, mods)` の結果を比べる。`cmdtype` を省くと空文字列になる。
- `[[case]]` の手順は、`mode`、`cmdtype`、`key` のどれか 1 つを持つ。
- `mode` の手順は `Input::set_mode` を、`cmdtype` の手順は `Input::set_cmdtype` を呼び、返った効果を `expect` と比べる。
- `key` の手順は `Input::key_down` を呼ぶ。返り値が `route` と合っていることを確かめる。経路が IME なら、`ime` の callback を順に呼び、最後に `finish_ime` を呼ぶ。手順全体の効果を、順番も含めて `expect` と比べる。経路が生なら、`ime` は「IME に渡したら起きたはずのこと」の記録であり、呼ばれない。
- `ime` の要素は `{ insert_text = "…" }`、`{ set_marked_text = "…", selected = N, selected_length = M }`、`{ unmark_text = true }`、`{ do_command = "selector:" }` のどれかである。`selected_length` は省くと 0 になる。`do_command` の値は、callback に届いた selector の記録である。`Input::do_command` には渡さない。
- `expect` の要素は `{ send_key = "…" }`、`{ send_text = "…" }`、`{ preedit = "…", selected = N, selected_length = M }`、`{ clear_preedit = true }`、`{ clear_preedit_at_flush = true }`、`{ discard_marked_text = true }` のどれかである。`send_key` と `send_text` は、どちらも `Effect::Send` と比べる。`preedit` の要素は、`selected_utf16` が `N..N + M` の `Effect::Preedit` と比べる。`selected_length` は省くと 0 になる。`golden.py check` は `send_key` の値を keys.toml と同じ方法で確かめる。

最低限、次の場面を含める。

- ルート表のすべての行。修飾キーの組み合わせと、cmdline の種類の表のすべての種類も含める。
- normal モードで、IME がかなモードでも `j` が生で届く。
- `:` の cmdline で、IME がかなモードでも `w` が生で届く。
- `/`、`?`、`@` の cmdline では IME を通す。
- `-` の cmdline では、IME がかなモードでも生で届く。
- `:` の中で `<C-r>=` に入ると生のまま、`<Esc>` で `:` に戻っても生のままになる。
- `:` の cmdline を `<CR>` で出て種類が空になった後は、`mode_change` が届く前でも、IME がかなモードのまま `j` が生で届く。
- `/` の cmdline で preedit が残ったまま種類が空になると、marked text を破棄し、preedit を消す。`normal` に戻るときは何もしない。
- insert で `<C-o>` を押すと、`normal` の間のキーは生で届き、`insert` に戻ると IME を通す。どちらの経路でも、入力ソースを切り替える効果は出ない。
- かなモードで `a` を押すと、marked text なしで「あ」が確定する。
- `k` で marked text が出て、`a` で「か」が確定する。preedit は、次の flush のフレームで消える。
- 変換で語全体が選ばれると、選んだ範囲は語の全体になる。
- 連文節変換で文節を移ると、選んだ範囲は変換中の文節と一緒に移る ([D65](decisions.md#d65-変換中の文節はime-が選んだ範囲を反転して描く))。
- かなモードの `l` と `q`、ascii モードの `C-j` は何も送らない。
- ▽ の状態で `C-j` を押すと、確定した文字列だけが送られ、改行は送られない。
- 確定の後に `doCommandBySelector` が呼ばれると、確定した文字列と元のキーの両方が送られる。
- composition のない矢印と `C-c` は `doCommandBySelector` を経由して生のキーとして届く。
- preedit のない `<Esc>` は IME に通さず、生で送る。
- ascii モードで `<` を打つと `<lt>` が送られる。
- macSKK の互換モードが送る `"\x0c"` と `""` の marked text は、preedit を残さない。
- preedit が残ったまま insert から normal に変わると、marked text を破棄し、preedit を消す。
- insert モードの Option 付きのキーと Cmd 付きのキーは、生で届く。
- cmdline と terminal のモードでも、IME を通す。

### guifont.toml と layout.toml

`guifont.toml` は `parse_guifont` の結果を、`layout.toml` は `grid_size` の結果を比べる。期待値は spec.md の規則から手で書く。

```toml
[[case]]
req = ["R5.1"]
input = "Foo\\,Bar:h11.5:w7, Menlo"
expect = [{ name = "Foo,Bar", height = 11.5, width = 7.0 }, { name = "Menlo" }]
```

```toml
[[case]]
req = ["R6.1"]
window = [800.0, 600.0]
cell = [7.5, 16.0]
expect = [106, 37]
```

### scale.toml

`scale::layout` の結果を比べる。期待値は、[spec.md の拡大の並び](spec.md#拡大の並び-r92r94) の規則から手で書く。

```toml
[[case]]
name = "2 倍の見出しの空白は文字で、空きセルは文字でない"
req = ["R9.2"]
cell_width = 14
scales = { a = 200 }
rows = [
	"A   B   ",
	"        ",
]
marks = [
	"apapap..",
	"pppppp..",
]
cursor = [0, 2]
roles = [
	"rrrrrr..",
	"rrrrrr..",
]

[[case.run]]
row = 0
col = 0
end = 6
percent = 200
reserved = true
chars = [[0, 1, 0, 28], [2, 1, 28, 56], [4, 1, 56, 84]]

[case.cursor_span]
run = 0
char = 1
left = 28
right = 56
```

- `rows` は grid の各行の文字列である。表示幅が 2 の文字は、その文字と、右半分の空文字列の 2 つのセルになる。
- `marks` は、各セルの印を 1 文字で書く。`.` は印なし、`p` は空き、ほかの英小文字は `scales` で決めた倍率の印である。`scales` の値は倍率の 100 倍で、100 より大きければ拡大、小さければ縮小である。
- 同じ英小文字のセルは、同じ hl の id を持つ。倍率が同じで hl の違うセルは、別の英小文字で書く。
- テストは、`grid_resize`、`hl_attr_define`、`grid_line`、`grid_cursor_goto`、`flush` の redraw の通知を作り、`Ui::handle` に渡す。`hl_attr_define` の `info` には、`NeovimGuiScaleNNN` か `NeovimGuiScalePad` を `hi_name` に持つ要素を 1 つ入れる。
- `cursor` は、`Ui::cursor` の行と列である。
- `roles` は、各セルの `Layout::role` を書く。`r` は `Run`、`o` は `Over`、`.` は `Plain` である。
- `[[case.run]]` は、`Layout::runs` を順に比べる。`chars` の各要素は、`col`、`width`、`left`、`right` である。`[[case.run]]` がなければ、並びは 1 つもない。
- `[case.cursor_span]` は、`Layout::cursor` と比べる。`char` を省くと `None` である。`[case.cursor_span]` がなければ、`Layout::cursor` は `None` である。TOML では、`cursor` の値と `[case.cursor]` の表を同じ case に書けないので、名前を分ける。

最低限、次の場面を含める。

- 倍率が 2、1.75、1.17 の並びの区間。`off(W)` の四捨五入が切り上がる場合と、切り捨てる場合。
- 全角文字を含む並び。
- 見出しの中の空白は拡大文字で、空きセルは文字でない。
- 予約行のある並び。予約行の範囲に印のないセルがあれば、そのセルは `Over` になる。
- float が空きセルを覆って、短く切れた並び。足りない列の、並びでも空きセルでもないセルは、文字の行でも予約行でも `Over` になる。予約行の空きセルは `Plain` のままである。
- 予約行の範囲に拡大文字がある並び、予約行の範囲にほかの並びの空きセルがある並び、予約行に空きセルが 1 つもない並び、grid の最後の行の並び。どれも `reserved` が false になる。ほかの並びの空きセルの場合は、下の行から並びを作る順と、行の順に並ぶ `Layout::runs` も確かめる。
- 折り返した見出しの各セグメント。予約行は、そのセグメントのすぐ下の、空きセルで埋まった続きの行である。
- showbreak のある、折り返した見出しの 2 つ目のセグメント。showbreak のセルは印を持たない。前のセグメントの予約行の showbreak のセルは `Over` になる。
- 倍率の違う拡大文字が隣り合うと、別の並びになる。
- 印のない文字で、並びが終わる。
- 縮小の文字で、並びが終わる。縮小の文字は、並びに入らず、`Plain` になる。
- 予約行の範囲に縮小の文字があり、その行のどこかに空きセルがある並び。縮小の文字は印のないセルとして扱われるので、`reserved` は true で、その文字は `Over` になる。
- 縮小の文字のすぐ上の拡大文字は、並びを始める。
- カーソルが拡大文字のセル、空きセル、並びの最後のセルの右隣の空白、並びの外にある場合。
- カーソルが、並びの最後のセルの右隣の、空白でない文字にある場合。`Layout::cursor` は `None` になる。
- カーソルが、短く切れた並びの最後のセルの右隣の空白にある場合。`Layout::cursor` は `None` になる。float が空きセルを覆った場合と、float が見出しの初めを覆って後ろの並びが 1 セル短い場合を含める。
- float が見出しの途中を覆い、カーソルが float の左端のセルの空白にある場合。前の並びは短く切れていない。`Layout::cursor` は、見出しの末尾と同じく、並びの横の範囲を持つ。
- カーソルが、ある並びの拡大文字のセルで、倍率の違うほかの並びの最後のセルの右隣でもある場合。カーソルは、拡大文字のセルとして扱われる。

### image.toml

`image::piece` の結果を比べる。期待値は、[spec.md の画像の印](spec.md#画像の印-r105-r106) の規則から手で書く。

```toml
[[case]]
name = "4 つの数は、id、行、列、幅の順に並ぶ"
req = ["R10.6"]
text = " \u0300\u0301\u0300\u0302\u0300\u0303\u0300\u0304"
expect = [1, 2, 3, 4]
```

- `text` は、セルの文字列である。結合文字は `\u` で書く。
- `expect` は、`Piece` の `id`、`row`、`col`、`cols` の順の整数の配列か、`None` を表す `"none"` である。

最低限、次の場合を含める。

- 4 つの数がどれも違う文字列。
- 上の桁が先に来る。`\u0301\u0300` は 112、`\u0300\u0301` は 1 である。
- U+036F は、桁の値 111 である。各数が 12543 の文字列も読める。
- 結合文字がすべて U+0300 の文字列は、C が 0 なので `"none"` になる。
- c が C − 1 なら読める。c が C の場合と、C より大きい場合は `"none"` になる。
- 結合文字が 7 つの文字列と、9 つの文字列は `"none"` になる。
- 先頭が空白でない文字列は `"none"` になる。
- U+02FF か U+0370 を含む文字列は `"none"` になる。どちらも、結合文字の範囲のすぐ外の文字である。
- 空文字列と、空白 1 つの文字列は `"none"` になる。

### mouse.toml

`mouse::cell`、`mouse::Pointer`、`mouse::Scroll::wheel` の結果を比べる。期待値は、[spec.md の位置](spec.md#位置-r113)、[ボタン](spec.md#ボタン-r111-r117-r118)、[ポインタの移動](spec.md#ポインタの移動-r114)、[ホイール](spec.md#ホイール-r115) の規則から手で書く。

```toml
[[cell]]
name = "2 倍の見出しの空きセルと予約行は、描いた文字のセルになる"
req = ["R11.3"]
cell_size = [10, 20]
scales = { a = 200 }
rows = [
	"A B     ",
	"        ",
	"x       ",
]
marks = [
	"apap....",
	"pppp....",
	"........",
]
points = [
	{ at = [15, 10], expect = [0, 0] },
	{ at = [25, 30], expect = [0, 2] },
	{ at = [45, 10], expect = [0, 4] },
	{ at = [-5, -30], expect = [0, 0] },
]
```

- `rows`、`marks`、`scales` は、`scale.toml` と同じ形で grid を書く。テストは、`scale.toml` と同じ通知で `Ui` を作り、`scale::layout` で並びを作る。`scale::layout` の `cell_width` は、`cell_size` の幅である。
- `cell_size` は、`mouse::cell` に渡すセルの幅と高さのピクセル数である。
- `points` の `at` は、`mouse::cell` に渡す `x` と `y` である。`expect` は、返る行と列である。

```toml
[[pointer]]
name = "押したボタンのドラッグは、届くたびに送る"
req = ["R11.2", "R11.4"]
calls = [
	{ call = "press left", mouse = true, expect = "press left" },
	{ call = "drag left", expect = "drag left" },
	{ call = "drag left", expect = "drag left" },
	{ call = "release right", expect = "none" },
	{ call = "drag left", expect = "drag left" },
	{ call = "release left", expect = "release left" },
	{ call = "moved", mouse = true, mousemoveevent = false, expect = "none" },
]
```

- `[[pointer]]` は、1 つの `Pointer::new` に、`calls` を順に `sends` で渡す。
- `call` は、`"press B"`、`"drag B"`、`"release B"`、`"moved"` のどれかである。`B` は、`left`、`right`、`middle`、`x1`、`x2` のどれかである。
- `mouse` と `mousemoveevent` を省くと false である。`press` は `mouse` を、`moved` は両方を使う。
- `expect` は、`sends` が false を返すなら `"none"` である。true を返すなら、渡した `Event` を `call` と同じ書き方で書いた文字列である。`Move` は `"move"` と書く。

```toml
[[scroll]]
name = "トラックパッドの量は、セル 1 つ分ごとに 1 回になる"
req = ["R11.5"]
events = [
	{ dy = -0.4, precise = true, began = true, expect = "none" },
	{ dy = -0.7, precise = true, expect = "down 1" },
	{ dx = 0.2, dy = -1.0, precise = true, expect = "down 1" },
]
```

- `[[scroll]]` は、1 つの `Scroll::new` に、`events` を順に `wheel` で渡す。
- `dx` と `dy` を省くと 0.0、`precise` と `began` を省くと false である。
- `expect` は、`"none"` か、向きと回数を空白でつないだ文字列である。向きは `up`、`down`、`left`、`right` である。

最低限、次の場面を含める。

- grid の左上、右下、grid の外の 4 方向。grid の外は、いちばん近いセルになる。
- 拡大の並びの、文字の行のセル、空きセル、予約行のセル。どれも、ポインタの下の文字の区間で列が決まる。
- 予約行の、最後の文字の区間より右のセル。行は文字の行になり、列は選んだセルの列のままになる。
- 倍率が 1.5 の並び。文字の区間の左端は、セルの左端と揃わない。
- 並びの最後の文字の区間の右端より右で、まだ並びのセルの上。列は、選んだセルの列のままになる。
- 短く切れた並びの、最後の文字がはみ出した列。そのセルが重ねか通常なら、選んだセルのままになる。
- 予約行の範囲の重ねのセル。補完のメニューのセルは、選んだセルのままになる。
- 予約行のない並び。文字の行だけが並びになる。
- マウスのホイールの量。0.3 は 1 回、1.0 は 1 回、2.6 は 3 回になる。向きは符号で決まる。
- トラックパッドの量を足していく場合。足した値の整数部分の回数になり、残りは次に足される。
- 足した値と符号の違う量で、足した値が 0 に戻る。
- `began` で、両方の軸の足した値が 0 に戻る。
- 縦と横の絶対値が同じなら縦を使い、使わなかった軸の量は捨てる。
- 縦の量が正なら `up`、横の量が正なら `left` になる。
- 縦を使った後に横を使い、また縦を使う。使わなかった軸の足した値は残る。
- トラックパッドの量の間に、マウスのホイールの量が来ても、足した値は変わらない。
- `mouse` が false の `press` と `moved` は送らず、ボタンも覚えない。その後の同じボタンの `drag` と `release` も送らない。
- 押したボタンの `press` が、`mouse` が false で来たら、送らずにそのボタンを忘れる。その後の同じボタンの `drag` と `release` も送らない。
- `press` の後に `mouse` が false になっても、そのボタンの `drag` と `release` は送る。
- `press`、`drag`、`release`、`moved` のどれの後でも、`drag` と `moved` を送る。
- 2 つのボタンを押したまま、それぞれの `drag` と `release` を送る。
- 押したボタンの `press` がまた来たら、新しい `press` として送る。
- `mousemoveevent` が false の `moved` は送らない。押したボタンがあっても、`moved` は送る。

## crates/app の接続テスト

`crates/app` のテストは、本物の nvim を GUI と同じ経路で起動し、`nvim::spawn` と `Session` だけで動かす。AppKit は使わない。次のコマンドで実行する。

```sh
cargo test -p neovim-gui
```

- nvim は `$SHELL -lc` を通して、`--clean -n -i NONE` と 40x8 の大きさで起動する。login shell の `PATH` に nvim がなければ、テストは失敗する。
- テストは `flush` のたびに条件を確かめる。どの条件も、10 秒待って満たされなければ失敗とする。
- 行は 0 から数える。条件は次の順に確かめる。
	1. 最初の `flush` で、大きさが 40x8 になり、行 1 が `~` で始まる。
	2. `i` を送ると、モードが `insert` になり、`Session` の `Input` は修飾なしの `j` を IME に通す。
	3. `hello<Esc>` を送ると、行 0 が `hello` で始まり、モードが `normal` になる。`Input` は `j` を生で送る。
	4. `:` を送ると、`Ui::cmdtype` が `:` になる。フックが正しいチャンネル番号で入ったことが、これで分かる。`Input` は `j` を生で送る。
	5. `<Esc>/` を送ると、`Ui::cmdtype` が `/` になり、`Input` は `j` を IME に通す。その後に `<Esc>` を送る。
	6. `:set columns=30` を送ると、大きさが 30x8 になる。その `flush` で `Session::follow_window` が 40x8 の `TryResize` を送り、大きさは 40x8 に戻る (R6.5)。
	7. `TryResize` で 1x1 を送る。nvim は、12x3 にした `flush`、返事、もう 1 つの `flush` を送る ([D15](decisions.md#d15-nvim-が決めた大きさでも描く))。テストは、これらが届くまで扱わずに待ち、まとめて `Session` に渡す。main も、描いている間に届いたバイト列をまとめて受け取る。大きさは 12x3 になり、`Session::follow_window` はどの `flush` でも何も送らない。
	8. `qa!` を送ると、reader が `Output::Exited` を届ける。その後には何も届かない。
- preedit がないので、どの手順でも `Input` は効果を返さない。
- 送り直すのが 1 回までであることは、別のテストで確かめる。40x8 で起動した nvim に、`columns` が 200 より小さければ `vim.schedule` で 200 にする `VimResized` の autocmd を入れ、`Session::send_keys` で `:set columns=300` を打つ。GUI は 40x8 を 1 回送り直した後は送らず、大きさは 200x8 で止まる。autocmd を消して `nvim_command` で `set columns=30` を実行しても、GUI は送り直さず、大きさは 30x8 のまま残る。`nvim_command` は `Input` ではないので、GUI はまた送り直せるようにはならない。`Session::fit` で 50x8 にした後は、`set columns=30` を実行すると、GUI は 50x8 を送り直す。2 回目の `set columns=30` では送り直さず、大きさは 30x8 のまま残る (R6.5、[D30](decisions.md#送り直すのは-1-回にする))。
- 人が打ったコマンドの後にまた送り直すことも、別のテストで確かめる。40x8 で起動した nvim で、`nvim_command` で `set columns=30` を 2 回実行する。GUI は 1 回目に 40x8 を送り直し、2 回目の 30x8 は残る。その後に、`Session::send_keys` で `:set columns=20` を 3 回打つと、GUI はどれにも 40x8 を送り直す (R6.5、[D30](decisions.md#送り直す回数))。
- ウィンドウがフォーカスを得た後にまた送り直すことも、別のテストで確かめる。40x8 で起動した nvim で、`nvim_command` で `set columns=30` を 2 回実行する。GUI は 1 回目に 40x8 を送り直し、2 回目の 30x8 は残る。その後に、`Session::set_focus` で false と true を送ってから、`nvim_command` で `set columns=20` を実行する。これを 3 回繰り返す。GUI はどれにも 40x8 を送り直す。1 回ごとに送り直しを使うので、最初のフォーカスでしか送り直せるようにしない GUI は、2 回目で送り直さない (R6.5、[D30](decisions.md#フォーカスで数え直す))。
- セルの大きさを送り直す規則も、別のテストで確かめる。40x8 で起動した nvim に、`ChanInfo` のたびに client info の名前と属性をバッファの行に足す autocmd を入れる。`Session::fit` に、40x8 のまま、起動時と同じ 7 × 14 のセルを渡し、次に 7.5 × 15 を渡す。nvim は `ChanInfo` を要求の後に起こすので、テストは `vim.schedule` で印の行を足し、その行が出るまで待つ。続けて 7.5 × 15 と 8 × 16 を渡し、また印の行を待つ。`ChanInfo` の行は、2 つの印の前に 1 つずつ出る。各行は、名前の `neovim-gui`、`neovim_gui_scale` の `2`、`neovim_gui_image` の `1`、そのときのセルの幅と高さを持つ。前と同じ大きさでは、GUI は送り直さない (R10.2)。
- `TryResize` を `SetClientInfo` より先に送ることも、別のテストで確かめる。40x8 で起動した nvim に、`VimResized` のたびに、`columns` と、`nvim_get_chan_info` が返すセルの幅を、行 0 に書く autocmd を入れる。`Session::fit` に、50x8 と 8 × 16 のセルを渡す。nvim は `VimResized` を次の要求を扱う前に起こすので、行 0 は `50 7` になる。`SetClientInfo` を先に送る GUI では、行 0 は `50 8` になる ([D57](decisions.md#d57-セルの大きさはclient-info-の属性で知らせる))。
- 画像の読み込みも、別のテストで確かめる。テストは、`Session` と本物の画像のスレッドを使う。テストは、nvim の通知を扱ってから、画像のスレッドの結果を `Session::loaded` に渡す。結果がどの通知の後に届くかを、テストが決めるためである。
	- nvim は `-c` で、pattern が `NeovimGuiImage` の User autocmd を定義する。autocmd は、返事の `data` を 1 行にして、バッファの末尾に足す。読めたときは `id`、`width`、`height` を書く。読めなかったときは、`id` と `error` の語を書く。
	- テストは、144 DPI の 560 × 336 ピクセルの PNG を、一時ディレクトリに作る。
	- id 1 にその PNG を、id 2 に相対パス `a.png` を load させる。id 2 はすぐに失敗し、id 1 は 280 × 168 ポイントで読める。
	- 読めた id 1 を、もう一度 load させる。これは失敗する。
	- id 3 を load させ、同じ `nvim_command` の中で unload させる。テストは、両方の通知を扱ってから、画像のスレッドの結果を渡す。この結果には、返事をしない。その後、id 3 をまた load させると、読める。
	- id 1 を unload させ、また load させる。これも読める。
	- バッファの行は、`2 error`、`1 280 168`、`1 error`、`3 280 168`、`1 280 168` の順になる (R10.3, R10.4)。
- `nvim::spawn` に GUI の作業ディレクトリとして `/` を渡すと、nvim の `getcwd()` は `HOME` になる。`crates/app/src` を渡すと、`getcwd()` はそのディレクトリになる。
- 起動していない GUI でファイルを開いたときの順も、別のテストで確かめる。nvim は `-c` で、pattern が `NeovimGuiOpen` の User autocmd を定義する。autocmd は `data.paths` をバッファの行にする。テストは、`Session::start` の直後に `Open` で 2 つのパスを送る。nvim はこの要求を `-c` より前に実行するので、`open.lua` が `VimEnter` まで待たなければ、そのときには autocmd がなく、何も起こらない。行 0 と行 1 が 2 つのパスになる (R8.3、[D42](decisions.md#initlua-より先に届く要求))。
- `call rpcnotify(0, 'bye') | qa!` を送ると、`bye` の通知が `Output::Exited` より先に届く。nvim が終わる前に書いたバイト列は、終了の知らせより先に main に届く。
- 起動引数に `--badflag` を足すと、nvim は stdout に何も書かずに終わる。`Output::Exited` は shell の終了コード 1 を伝える。その後には何も届かない。
- reader が待ち始める前に終わったプロセスは、別のテストで確かめる。`nvim::spawn` を通すと、shell はこの順では終わらない。テストは、`printf bye; exit 7` を実行する `/bin/sh` を、stdout を pipe にして起動する。プロセスが終わった後、`wait` する前に、pipe と pid を `read_until_exit` に渡す。`bye` が届き、エラーは返らない。その後の `wait` は終了コード 7 を返す ([D28](decisions.md#待ち始める前に終わったプロセス))。
- `crates/app/tests/login_shell.rs` は、GUI を `run_inactive` で子プロセスとして起動する。`run_inactive` は main スレッドで動くので、子プロセスはテスト自身の実行ファイルである。`SHELL=/bin/zsh` とし、`HOME` と `ZDOTDIR` を一時ディレクトリにする。GUI の標準エラーは、一時ディレクトリのファイルに書かせる。`.zprofile` と nvim の起動引数を変えて、次の 4 つを確かめる。どれも、GUI が 10 秒以内に終わらなければ失敗とする。GUI は、nvim が返事をする前に終わると終了コード 1 で終わるので、終了コード 0 は nvim が動いたことも示す。
	- `.zprofile` が `echo 'ようこそ'` を実行し、nvim は `-c qa!` で終わる。GUI は終了コード 0 で終わる。`echo` の行は、GUI の標準エラーに出る ([D34](decisions.md#d34-nvim-との-pipe-は-shell-の-fd-3-と-fd-4-で渡す))。
	- `.zprofile` が `read -r _` を実行し、nvim は `-c qa!` で終わる。GUI は終了コード 0 で終わる ([D34](decisions.md#d34-nvim-との-pipe-は-shell-の-fd-3-と-fd-4-で渡す))。
	- `.zprofile` が `sleep 20 &!` を実行し、nvim は `-c qa!` で終わる。GUI は終了コード 0 で終わる。背景の `sleep` は、nvim の stdout になる pipe を fd 4 で持ったまま残る ([D28](decisions.md#d28-gui-は-nvim-のプロセスが終わったら終わる))。`sleep` は GUI の標準エラーも持ったまま残る。標準エラーをファイルにするのは、pipe だと、テストが `sleep` の終わりまで読み終えられないからである。
	- `.zprofile` が `echo` で 1 行を書き、`PATH` を `/usr/bin:/bin` にする。nvim には `-c` を渡さない。その行があっても、GUI は終了コード 1 で終わり、`exit status: 127` を標準エラーに書く ([起動できないとき](spec.md#起動できないとき-r19))。
- `SHELL` の値の検査は、設定されていない、`/bin/csh`、`/bin/tcsh`、`tcsh` を失敗とし、`/bin/zsh` を通す。
- 別のテストは、プラグインが GUI に要求を送った後も、nvim が入力を処理することを確かめる。`ihello<Esc>` の後に、`:silent! call rpcrequest(nvim_list_uis()[0].chan, 'gui_query')<CR>Abye<Esc>` を 1 回の `Input` で送る。`<CR>` の後のキーは、`rpcrequest` が戻るまで処理されない。GUI がエラーで返事をすると、行 0 が `hellobye` になる (issue #16)。
- 別のテストは、`neovim_gui_url` への返事を確かめる。1 つ目の `Command` で、行 0 の `link text` の `link` に、`url` が `https://example.com` の extmark を置く。描き直しが届いてから、2 つ目の `Command` で、`rpcrequest(nvim_list_uis()[0].chan, 'neovim_gui_url', 0, 1)` と、列を 6 にした結果を、`string()` で行 1 と行 2 に書く。行 1 は `'https://example.com'`、行 2 は `v:null` になる (R11.9)。nvim 0.13.0 で、この手順を 3 回試し、3 回ともこうなった。
- 別のテストは、nvim が GUI に送った要求が 2 つ重なっても、nvim が入力を処理することを確かめる。`call rpcrequest(nvim_list_uis()[0].chan, 'first')` を `Command` で送り、続けて `'second'` を送る同じ形の `Command` を送る。nvim は `first` への返事を待つ間に 2 つ目の `Command` を処理するので、`second` の要求は `first` の中に重なる。テストは 2 つの要求が届くまで扱わずに待ち、まとめて `Session` に渡す。GUI は届いた順に返事をする。その後に `ihello<Esc>` を送ると、行 0 が `hello` になる。`SetClientInfo` を送らない GUI では、nvim は `first` への返事でチャンネルを閉じて終了する。
- テストが失敗しても nvim は残らない。`Nvim` は drop されるときに、動いている nvim を kill する。
- 同じコマンドで、`guifont` の照合、文字のラスタライズ、atlas の棚の詰め方、atlas が一杯になったと扱う条件、フレームのインスタンスの列、画像の切れ端の位置と順、インスタンス描画の分け方、最後のフレームが持つ画像のテクスチャ、preedit の並べ方、preedit で atlas が一杯になったときの作り直し、ImageIO での画像のファイルの読み込み、画像の mipmap のテクスチャ、画像の id ごとの状態と返事、画像のスレッドのテクスチャの device、`NSEvent` から `KeyEvent` への変換、引数の引用、起動引数の解釈の単体テストも動く。
- 引数の引用のテストは、`SHELL`、`/bin/sh`、`/bin/bash`、`/bin/zsh`、`/bin/dash`、`/bin/ksh` と、`PATH` に fish があれば fish に、`-lc` で引数を渡す。`HOME` と作業ディレクトリは一時ディレクトリにする。どの shell でも、引数が変わらずに届き、引数の中のコマンド置換が動かないことを確かめる ([D39](decisions.md#d39-fish-でも引数を変えずに渡す))。

## crates/app の AppKit テスト

`crates/app/tests/appkit.rs` は、本物の nvim と AppKit で GUI を動かし、キーと IME の経路を確かめる。`cargo test -p neovim-gui` で一緒に動く。1 つだけ動かすには、次のコマンドを使う。

```sh
cargo test -p neovim-gui --test appkit
```

- `crates/app` は lib と、lib の `run` を呼ぶだけの bin に分かれている。テストは `harness = false` の実行ファイルで、main スレッドで lib の `run_inactive` を呼ぶ。手順は別のスレッドから main のキューに送り、`with_ui` で画面の状態を確かめる。
- `run_inactive` は `run` と同じ GUI を動かすが、アプリの activation policy を `Prohibited` にし、最初のフレームで `activate` を呼ばない。`Prohibited` のアプリは macOS が前面に出さない。ウィンドウは画面に出るので、描画とスクリーンショットは `run` と同じように確かめられる。bin は `run` を呼ぶので、アプリを前面に出す。
- nvim は `--clean -n -i NONE` と、確かめるための `-c` と `--cmd` で起動する。nvim が受け付ける `-c` は 10 個までなので、残りは `--cmd` で渡す。`run_inactive` は保存名を空にし、受け取った引数をそのまま nvim に渡す。保存名が空なら AppKit はウィンドウの位置を保存しないので、テストは defaults に何も残さない。
- テスト中、アプリは一度も前面に出ない。前面に出ると、ほかのアプリに向けたキーが届くからである ([D17](decisions.md#d17-ctrl-と-cmd-のキーは-performkeyequivalent-で受ける))。
- 条件を待つ間、テストは確かめるたびに `NSApp.isActive()` が false であることも確かめる。true なら失敗とする。
- テスト中にウィンドウをクリックすると前面に出るので、触らない。ほかのアプリでキーを打つのはかまわない。
- キーは `NSEvent` の `keyEventWithType:…` で作る。前面にないアプリでは、AppKit は `performKeyEquivalent:` を呼ばない。そこでテストは、key window の AppKit と同じ順に、まずウィンドウの `performKeyEquivalent:` に渡し、NO なら `NSApp` の `sendEvent:` に渡す。
- IME は、macSKK が呼ぶのと同じ `NSTextInputClient` のメソッドをビューに直接呼んで確かめる。
- 画面に出たものは、`CGWindowListCreateImage` で取った GUI のウィンドウの画像で確かめる。画像はウィンドウサーバーが持つウィンドウの内容なので、ウィンドウがほかのウィンドウに隠れていても確かめられる。
- テストは、最初に `caffeinate -d -u -w <テストの pid>` を起動する。ディスプレイが眠っている間は、ウィンドウサーバーが別の大きさの黒い画像を返すからである。`-u` は、消えている画面をつける。`-d` は、画面が眠るのを止める。`-w` があるので、テストのプロセスが終わると caffeinate も終わる。テストが途中で失敗しても、caffeinate は残らない。
- 条件は次の順に確かめる。どの条件も、10 秒待って満たされなければ失敗とする。
	1. 最初のフレームで、行 0 が `10` になる。
	2. Cmd+r を `performKeyEquivalent:` が受ける。`<D-r>` の対応付けは、`cursorline` を入れ、CursorLine を赤にして `redraw` し、青にする。nvim は `flush` を 2 つ送る。テストは、Cmd+r を送った main のブロックの中で 200 ms 待つ。そのため、main が次にバイト列を受け取るとき、両方の `flush` が手元にある。main は 2 つ目の `flush` だけを描く。`Ui` の行 0 が青になった後、テストはほかのイベントを送らずに待ち、ウィンドウの行 0 の中央が青になる ([D19](decisions.md#d19-present-のたびに-core-animation-の-transaction-を-commit-する))。
	3. Ctrl+a で、行 0 が `11` になる。`performKeyEquivalent:` と `keyDown:` の両方に届くと 12 になる。
	4. `j` で、カーソルが行 1 に動く。
	5. `:` と `w` で、`Ui::cmdtype` が `:` になり、最後の行が `:w` になる。`<Esc>` でモードが `normal` に戻る。
	6. Cmd+s を `performKeyEquivalent:` が受け、`<D-s>` の対応付けがタイトルを `cmd-s` にする。
	7. Ctrl+Tab を `performKeyEquivalent:` が受け、`<C-Tab>` の対応付けがタイトルを `ctrl-tab` にする。
	8. `NSWindowDidResignKeyNotification` を投げると、`FocusLost` の autocmd がタイトルを `lost` にする。`NSWindowDidBecomeKeyNotification` では `FocusGained` が `gained` にする。前面のアプリを切り替える代わりに、AppKit がウィンドウの delegate に送る通知を投げる。
	9. `ApplePressAndHoldEnabled` が、登録した既定値の中で NO になっている。
	10. `o` で、insert モードになる。`setMarkedText` に `▽か` を渡すと、`markedRange` が `(0, 2)` になる。`firstRectForCharacterRange` は、行 2、列 0 のセルの矩形をスクリーン座標で返す。
	11. main スレッドを止めたまま `insertText` に `漢字` を渡し、200 ms 後にウィンドウを撮る。`か` の 2 セルには、preedit が見えたままである (R4.9)。止めている間、GUI は nvim の flush を処理しないので、確定の直後の画面が撮れる。列 0 には nvim のカーソルがあるので、`か` のセルだけを見る。その後、行 2 が `漢字` になり、preedit は消える。preedit の `▽か` は nvim に届かない。
	12. `setMarkedText` に `▽あ` を渡す。ウィンドウでは、行 2 の列 4 から 7 に、行の背景色と違う画素が出る。`▽あ` は列 4 から 6 を使い、preedit のカーソルは列 7 にある。その後、Cmd+e の `<D-e>` を生で送る。`inoremap <D-e> <Esc>` でモードが `normal` になると、経路が生に変わるので、preedit は消える。ウィンドウの列 4 から 7 は、行の背景色だけになる (R3.8)。行 2 は `漢字` のままで、行 0 は `11` のままである。
	13. `A` で insert モードに入り、`a` を `sendEvent:` で送る。前面にないアプリでは、入力ソースが macSKK でも、`a` は macSKK に届かない ([D20](decisions.md#前面にないアプリではキーは-macskk-に届かない))。その後、`insertText` に ESC を渡すと、モードが `normal` に戻る。`insertText` の制御文字を取り除かないこと (R3.5) を確かめる。macSKK も `cancel` に割り当てていない `<Esc>` をこう送るが、実機ではこの ESC はビューに届かない ([D22](decisions.md#d22-preedit-のない-esc-は-ime-に通さない))。テストは、`a` の結果を表示するだけで、確かめない。表示するのは、`a` の直後に marked text があったかどうかと、モードが `normal` に戻った後の行 2 である。nvim は入力を届いた順に扱うので、`normal` に戻ったときには、`a` が行 2 に入ったかどうかが決まっている。そのため、テストは決まった時間を待たない。
	14. `o` で行 3 に insert モードで入り、`insertText` で、右から 5 列目まで空白を入れる。preedit がないので、`firstRectForCharacterRange` はカーソルのセルを返す。さらに空白を 4 つ入れて、カーソルを最後の列に置く。`setMarkedText` に `かな` を渡すと、preedit は 4 列左にずれ、右隣のカーソルが最後の列に来る (R4.3)。ウィンドウでは、右から 5 列目から 2 列目に、行の背景色と違う画素が出る。空白を使うのは、preedit を描く前に、その列が行の背景色だけになるようにするためである。`firstRectForCharacterRange` は、右から 5 列目のセルを返す。その後、Cmd+e の `<D-e>` を生で送り、モードが `normal` に戻る。
	15. `██` の 2 つの `█` は、どちらも前景色が `#fe0000`、背景色が `#0000fe` で、左だけが dim である。ウィンドウで、右のセルの中央は `#fe0000` になり、左のセルの中央は `#7f007f` になる ([D25](decisions.md#d25-dim-は前景色と背景色を半分ずつ混ぜて描く))。右のセルでは、`█` がセルの中央を覆い、前景色がそのまま見えることを確かめる。右のセルの上端から 1 ポイント下も `#fe0000` になる。`█` はセルを埋める矩形で描くからである ([ブロック要素](spec.md#ブロック要素-r410))。起動時のフォントの Menlo では、`█` の字形はセルの上端に届かないので、字形で描くとこの位置に背景色が見える ([D35](decisions.md#d35-ブロック要素はフォントの字形でなく矩形で描く))。セルの位置は、10 で `firstRectForCharacterRange` が返した矩形の大きさから求める。
	16. Cmd+j を `performKeyEquivalent:` が受ける。`<D-j>` の対応付けは、`sleep 2` の job を `jobwait()` で 1 ms ずつ待ち、終わったら既定の背景色を `#00fe00` にする。vim-fugitive の `:Git push` も、同じ形で git を待つ。nvim は待つ間に 1 秒あたり約 870 回 `flush` を送る。Cmd+j を送ってから 4 秒以内に、ウィンドウの中央が `#00fe00` になる ([D27](decisions.md#d27-手元の最後の-flush-だけを描く))。テストはウィンドウを撮るたびに main のキューも通るので、画面の遅れと main の遅れの両方が時間に入る。
	17. Cmd+g を `performKeyEquivalent:` が受ける。`<D-g>` の対応付けは、`columns=300`、`lines=100`、`titlestring=resized` を設定する。modeline の `columns` と `lines` も、同じように nvim の大きさを変える。タイトルが `resized` になり、`Ui::size` は Cmd+g の前の大きさに戻る (R6.5)。
	18. テストは、自分のプロセスに `kAEOpenDocuments` の Apple Event を送る。直接の引数は、一時ディレクトリの `a.txt` と `b.txt` のファイルの URL の並びである。`--cmd` で定義した `NeovimGuiOpen` の autocmd は、届いたパスのファイル名をつなげて、タイトルを `open a.txt b.txt` にする。AppKit が `application:openURLs:` を呼び、GUI が 2 つのパスを 1 つの `Open` で送ったことが、これで分かる (R8.2)。
	19. `ggjj$` で、カーソルを行 2 の末尾に置く。`cursorline` の背景が行 2 に移ってから、`漢` の右半分の画素を覚える。`0` でカーソルを `漢` に置くと、normal モードの `Block` が `漢` の 2 セルを覆い、右半分の画素が変わる。normal モードは、空の `guicursor` の insert モードと同じく `Block` を描く。`setMarkedText` に、カーソルを先頭に置いた `a` を渡す。preedit は `漢` の左半分だけを覆う。右半分の画素は、覚えた画素に戻る (issue #106)。preedit がある間は、フレームのカーソルを描かないからである ([preedit](spec.md#preedit-r43-r48-r49))。その後、`setMarkedText` に空の文字列を渡して、preedit を消す。
	20. Cmd+h を `performKeyEquivalent:` が受ける。`--cmd` で定義した `<D-h>` の対応付けは、プラグインを使わずに、倍率の印を付ける。`NeovimGuiScale200` を前景色 `#fe00fe` の bold で、`NeovimGuiScalePad` を bold で定義する。バッファを `body`、`AB`、`tail` の 3 行にし、`AB` に `NeovimGuiScale200` の extmark を付ける。`A` と `B` の後ろに、空きの空白 1 つの inline の virt_text を置く。`AB` の下に、空きの空白の virt_lines を 1 行置く。`cursorline` は切る。行 1 が文字の行、行 2 が予約行になる。ウィンドウでは、予約行の列 0 から 3 に `#fe00fe` の画素が出る。2 倍の文字の下の部分が予約行に描かれるからである (R9.2)。
	21. `j` でカーソルを `A` に置く。予約行の左下の角から右と上に 1 ポイント入った画素が `#fe00fe` になる。`Block` のカーソルは、`A` の区間に 2 行の高さで、`A` の前景色で描かれるからである (R9.7)。この画素は `A` の字形の下にある。`firstRectForCharacterRange` は、`A` の区間の矩形を返す。幅は 2 セル、高さは 2 行で、上端は文字の行の上端である (R9.9)。
	22. `A` で、行の末尾から insert モードに入る。カーソルは列 4 にある。`setMarkedText` に `か` を渡すと、予約行の列 5 から 7 に、背景色と違う画素が出る。preedit は 2 倍で列 4 から 7 に描かれ、文字の下の部分が予約行に入るからである (R9.8)。列 4 と列 8 には、フレームと preedit の縦線のカーソルがあるので見ない。`firstRectForCharacterRange` は、`か` の区間の矩形を返す。左端は列 4、幅は 4 セル、高さは 2 行である (R9.9)。その後、Cmd+e の `<D-e>` で normal モードに戻る。
	23. Cmd+i を `performKeyEquivalent:` が受ける。`--cmd` で定義した `<D-i>` の対応付けは、プラグインを使わずに画像を置く。
		- テストは、GUI を起動する前に、28 × 28 ピクセルの PNG を 144 DPI で一時ディレクトリに作る。左半分は `#2a7f62`、右半分は `#d2552d` である。
		- `<D-i>` は、GUI のチャンネルに、id 1 でこのファイルの load を送る。
		- `NeovimGuiImage` の autocmd は、返事の `width` と `height` と、属性のセルの大きさから、[置き場所](spec.md#置き場所) の式で C と R を決める。
		- autocmd は、最後の行の下に `virt_lines` を置く。1 行目は、背景色が 2 つの色の空白 2 つで、比べるための行である。その下の行は、spec.md の `cell()` で作った画像のセルである。
		- タイトルは `image 2x1` になる。14 × 14 ポイントの画像は、7 × 14 ポイントのセルで 2 列 1 行だからである。
		- ウィンドウでは、画像のセルの 2 つの中央が、すぐ上の比べる行の同じ列の中央と同じ色になる (R10.3, R10.7)。2 つの色と、画像の行の列 5 の背景は、どれも違う。
		- 色は、決まった RGB の値と比べない。ウィンドウの画像の色は、ディスプレイの色の変換を通るからである。同じウィンドウの中の、同じ色で描いたセルと比べる。
	24. Cmd+u の `<D-u>` は、id 1 の unload を送り、タイトルを `unloaded` にする。タイトルが変わるので、nvim は unload の後に `flush` を送る。ウィンドウでは、画像のセル 2 つのすべての画素が、同じ行の列 5 の背景と同じになる。文字も描かない (R10.4, R10.10)。
	25. `0` で、カーソルを行 1、列 0 の `A` に置く。ビューの `mouseDown:` と `mouseUp:` に、`mouseEventWithType:…` で作った左ボタンの `NSEvent` を渡す。`locationInWindow` は、予約行の列 3 のセルの中央である。列 3 は、`B` の右半分の下である。`Ui::cursor` は、行 1、列 2 の `B` になる (R11.1, R11.3)。予約行のセルをそのまま送ると、nvim はカーソルを行の先頭の `A` に置くので、この条件は満たされない。nvim 0.13.0 は、下の virt_lines のセルのクリックでも、カーソルを行の先頭に置いた。headless の nvim で、`nvim_input_mouse` で確かめた (1 回)。nvim は、`--clean` の既定の `mouse=nvi` で動く。
	26. `:set mouse=` を打ち、`Ui::mouse` が false になるのを待つ。行 1 の列 0 のセルの中央で、同じようにクリックする。その後に `:set mouse=a` を打ち、`Ui::mouse` が true に戻っても、`Ui::cursor` は `B` のままである (R11.2)。
	27. `CGEventCreateScrollWheelEvent2` で、行の単位で縦に −3 の量の event を作る。この関数は整数の量しか受け取らないので、`CGEventSetDoubleValueField` で `kCGScrollWheelEventFixedPtDeltaAxis1` を −2.6 にする。`NSEvent` の `eventWithCGEvent:` で、`hasPreciseScrollingDeltas` が false で `scrollingDeltaY` が約 −2.6 の event になる。それをビューの `scrollWheel:` に渡す。`--cmd` で定義した `<ScrollWheelDown>` の対応付けは、呼ばれた回数をタイトルに書く。タイトルは `wheel 3` になる (R11.5)。
		- event の元には、`kCGEventSourceStatePrivate` で作った `CGEventSource` を渡す。
		- 元を渡さない event は、そのときのキーボードの状態を持つ。テスト中にほかのアプリで修飾キーを押していると、event もその修飾キーを持つ。そのとき GUI は、`<S-ScrollWheelDown>` などを送るので、`<ScrollWheelDown>` の対応付けは動かない。
		- 元を渡さない event は、量が 0 になることもある。そのとき GUI は何も送らない。
		- 2026-12-12 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で確かめた。人がこの Mac を使っている間に、元を渡さない event と、private の元の event を、10 ms ごとに 400 個ずつ作った。これを 3 回測った。
		- 元を渡さない event は、各回 400 個のうち、46 個から 81 個が修飾キーを持ち、0 個から 35 個の量が 0 だった。private の元の event は、3 回とも、修飾キーを持たず、量も 0 にならなかった。
	28. ビューの `mouseMoved:` に、`mouseEventWithType:…` で作った `NSEvent` を 4 つ渡す。`locationInWindow` は、行 3 の列 5、列 5、列 6、列 6 のセルの中央である。行 3 は `tail` の行である。その後に Cmd+m を送る。`--cmd` で定義した `<MouseMove>` と `<LeftDrag>` の対応付けは、呼ばれた回数を数える。`<D-m>` の対応付けは、2 つの回数をタイトルに書く。タイトルは `move 0 drag 0` になる (R11.4)。`mousemoveevent` は、`--clean` の既定の off である。nvim は入力を届いた順に扱うので、`<D-m>` が動くときには、その前に GUI が送った操作をすべて扱い終えている。
	29. `:set mousemoveevent` を打ち、`Ui::mousemoveevent` が true になるのを待つ。同じ 4 つの `NSEvent` を `mouseMoved:` に渡し、Cmd+m を送る。タイトルは `move 2 drag 0` になる (R11.4)。`<MouseMove>` は、セルが変わるたびに 1 回動く。同じセルの 2 つ目の `Move` は、nvim が捨てる ([D68](decisions.md#同じセルの-drag-と-move))。
	30. 行 3 の列 1 のセルの中央の `NSEvent` を、`mouseDown:` に渡す。`Ui::cursor` は、行 3、列 1 になる。その後に、`mouseDragged:` に `NSEvent` を 4 つ渡す。`locationInWindow` は、行 3 の列 1、列 2、列 2、列 1 のセルの中央である。続けて、列 1 のセルの中央の `NSEvent` を `mouseUp:` に渡し、Cmd+m を送る。タイトルは `move 2 drag 2` になる (R11.1, R11.4)。`<LeftDrag>` は、押したセルの後、セルが変わるたびに 1 回動く。`Ui::cursor` は、行 3、列 1 のままである。
		- テストは、`Ui::cursor` が変わるのを待ってから、ドラッグを渡す。nvim は、押す操作を扱うときに、それまでに受け取った最後の操作の位置を使うからである。
		- ドラッグは、押したセルに戻ってから離す。nvim は、ほかのセルで離す操作で、押したセルから離したセルまでを選ぶからである。対応付けがドラッグを受けていても選ぶ。visual モードでは、`<D-m>` の対応付けは動かない。
		- 2026-12-12 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、nvim 0.13.0 で確かめた。nvim は `--embed --clean -n -i NONE` で起動し、40x10 で attach した。`mouse=a` と `mousemoveevent` にし、normal モードの `<LeftDrag>` を、呼ばれた回数を数える対応付けにした。操作は `nvim_input_mouse` で送った。各 5 回である。
		- (3, 5) の `press` の 0.2 秒後に、(3, 5)、(3, 6)、(3, 6)、(3, 7) の `drag` と (3, 7) の `release` を、返事を待たずに続けて送った。5 回とも、visual モードになり、カーソルは (3, 7) に移った。
		- `drag` を (3, 5)、(3, 6)、(3, 6)、(3, 5) に、`release` を (3, 5) に変えた。5 回とも、normal モードのままで、カーソルは (3, 5) に残った。対応付けは、どちらも 5 回とも 2 回動いた。
		- `press` と (3, 5)、(3, 6)、(3, 6)、(3, 7) の `drag` を、返事を待たずに続けて送った。これを 2 度測った。カーソルは、1 度目は 5 回のうち 4 回、2 度目は 5 回とも、(3, 6) に移った。残りの 1 回は (3, 5) に移った。
	31. テストは、`NSDraggingInfo` に従う小さなオブジェクトを作り、ビューの `draggingEntered:` と `performDragOperation:` に渡す。オブジェクトの `draggingPasteboard` は、`pasteboardWithUniqueName` で作った pasteboard である。
		- 一時ディレクトリの `a.txt` と `b.txt` のファイルの URL を書くと、`draggingEntered:` は `NSDragOperationCopy` を返す。`performDragOperation:` は YES を返す。
		- `performDragOperation:` の後に、pasteboard を `releaseGlobally` で手放す。
		- `--cmd` で定義した `NeovimGuiDrop` の autocmd は、届いたパスのファイル名をつなげて、タイトルを `drop a.txt b.txt` にする (R8.5)。`NeovimGuiOpen` の autocmd は動かない。
		- GUI は、ドロップの後に `activate` と `makeKeyAndOrderFront:` を呼ぶ。`run_inactive` のアプリは `Prohibited` なので、前面に出ない。テストは、ほかの条件と同じく `NSApp.isActive()` が false であることを確かめる。ウィンドウも key にならないので、`FocusGained` の autocmd はタイトルを変えない。
		- タイトルが `drop a.txt b.txt` になった後に、`:` を打つ。`Ui::cmdtype` が `:` になったときも、タイトルは `drop a.txt b.txt` のままである。nvim は要求を届いた順に扱うので、`:` が出たときには、ドロップで GUI が送ったものをすべて扱い終えている。その後に `<Esc>` で normal モードに戻る。
	32. `NSApp` の `terminate:` で、nvim が `confirm qa` の問い合わせを出し、GUI は終わらない。問い合わせの種類は `-` で生のキーを受けるので、テストは `c` のキーを `sendEvent:` で送って取り消す。
	33. `:set nomod` で変更をなくした後、`terminate:` で nvim が終わり、GUI が終了コード 0 で終わる。
- 最後の条件より前に GUI が終わると、`atexit` の処理が終了コードを 1 にする。条件を満たさなかったときも、終了コードは 1 である。

## 手動で確認すること

次の項目は、実機の IME でしか確かめられない。IME は、sokki と書いた項目では sokki、ほかの項目では macSKK である。リリースの前に、すべてを手で確認する。

手で打つ代わりに、GUI を前面に出し、CGEvent から作ったキーをプロセスの中から `sendEvent:` に渡してもよい。キーは本物の macSKK に届く ([D20](decisions.md#前面のアプリではcgevent-から作ったキーは-macskk-に届く))。前面に出している間、使う人のキーは GUI に入る。そのため、AppKit テストはこの方法を使わない。

| 操作 | 期待する結果 | 要件 |
|---|---|---|
| insert で、かなモードの `l` | ascii モードになり、何も入力されない | R3.4 |
| insert で、かなモードの `q` | カタカナモードになり、何も入力されない | R3.4 |
| insert で、ascii モードの `C-j` | かなモードになり、改行されない | R3.4 |
| insert で、かなモードの `aiu` | 「あいう」が入力される | R3.5 |
| insert で、`Kanji` からの変換と確定 | 候補ウィンドウが preedit の下に出る。変換中の語は反転し、preedit のカーソルは見えない。確定の瞬間にも語は消えず、選んだ漢字が入る | R3.6, R3.9, R4.8, R4.9 |
| insert で、カーソルを右端の列に置いて `Kanji` から変換 | preedit は左にずれ、preedit の右隣の 1 セルが最後の列に来る。元のカーソルは見えない。候補ウィンドウは、ずれた preedit の下に出る | R3.9, R4.3, R4.8 |
| sokki の insert で、`Watashinonamae` を変換し、`→` と `←` で文節を移る | 変換中の文節だけが反転する。反転は文節と一緒に移る。preedit のカーソルは見えない | R4.8 |
| sokki の terminal で、`Watashinonamae` を変換し、`→` と `←` で文節を移る | insert と同じに見える。反転した文節の右隣に `Block` は出ない | R4.8 |
| ▽ の状態で `C-j` | 確定し、改行されない | R3.1 |
| ▽ の状態で `<Esc>` | `<Esc>` は macSKK に渡る。今の macSKK の設定は `<Esc>` を `cancel` に割り当てていないので、macSKK は ESC を未確定の文字列に足し、insert のままになる ([D20](decisions.md#d20-inserttext-の制御文字は取り除かない)) | R3.6, R3.14 |
| かなモードで「あ」を確定した後に `<Esc>`、すぐに `j` | normal に戻り、カーソルが下に動く ([D22](decisions.md#d22-preedit-のない-esc-は-ime-に通さない)) | R3.2, R3.14 |
| normal で、かなモードのまま `j` を押し続ける | カーソルが下に動き続ける | R3.2, R1.6 |
| insert のかなモードで `<C-o>l` の後に `a` | カーソルが右に動き、「あ」が入力される | R3.1, R3.11 |
| かなモードのまま `:w<CR>` | 保存される | R3.1, R3.11 |
| かなモードのまま `/` で日本語を入力して検索 | 一致した位置に移動する | R3.1 |
| insert のかなモードで `<Esc>`、`i`、`a` | 「あ」が入力される | R3.11 |
| `:terminal` の terminal モードで日本語を入力 | shell に日本語が入る | R3.1 |
| Dock から起動して `:!which macism node clangd` | 3 つのパスが表示される | R1.1 |
| Dock から起動して `:pwd` | `HOME` のディレクトリが表示される | R1.8 |
| Dock から起動し、`:lua =vim.api.nvim_get_chan_info(vim.api.nvim_list_uis()[1].chan).client.version` | `commit` に `.app` を作ったコミットが表示される | R1.10 |
| `SHELL=/bin/tcsh` で `.app` の実行ファイルを起動 | csh と tcsh に対応しないことを示す alert が出る。閉じると終了コード 1 で終わる | R1.9 |
| login shell の `PATH` に nvim がない状態で起動 | shell のコマンドと `exit status: 127` を示す alert が出る | R1.9 |
| `.rs`、`.txt`、`.gitignore` のファイルを Finder で Control キーを押しながらクリックし、「このアプリケーションで開く」を見る | neovim-gui が出る。既定のアプリは変わらない | R8.1 |
| フォルダを Finder で Control キーを押しながらクリックし、「このアプリケーションで開く」を見る | neovim-gui は出ない | R8.1 |
| GUI が動いているときに、Finder で 2 つのファイルを選び、「このアプリケーションで開く」で neovim-gui を選ぶ | init.lua の `NeovimGuiOpen` の autocmd が、2 つのファイルを開く | R8.2 |
| Dock の GUI のアイコンにファイルをドロップ | init.lua の `NeovimGuiOpen` の autocmd が、ファイルを開く | R8.2 |
| GUI が動いていないときに、Finder の「このアプリケーションで開く」で neovim-gui を選ぶ | GUI が起動し、init.lua の `NeovimGuiOpen` の autocmd がファイルを開く | R8.3 |
| Finder で 2 つのファイルを選び、GUI のウィンドウにドロップ | ドラッグ アンド ドロップの間、ポインタに `+` が付く。init.lua の `NeovimGuiDrop` の autocmd に、2 つのパスが届く。`NeovimGuiOpen` の autocmd は動かない。GUI が前面に出て、すぐにキーを打てる。前面に出なければ、[D67](decisions.md#前面に出す) を見直す | R8.5, R8.7 |
| `:terminal` で Claude Code を動かし、Finder の画像をウィンドウにドロップ | spec.md の例の autocmd がパスを貼り、Claude Code が画像として受け取る | R8.5 |
| macOS のスクリーンショットのサムネイルを、ウィンドウにドロップ | ファイルの URL を持てば、`NeovimGuiDrop` の autocmd にパスが届く。持たなければ、ポインタに `+` が付かず、何も起こらない。どちらだったかを [D67](decisions.md#ファイルの-url-を持たないドラッグ) に書く | R8.6 |
| Finder のフォルダをウィンドウにドロップ | `NeovimGuiDrop` の autocmd に、フォルダのパスが届く | R8.6 |
| ほかのアプリで選んだ文字列を、ウィンドウにドラッグ アンド ドロップ | ポインタに `+` が付かず、ドロップしても何も起こらない | R8.6 |
| `mouse=` で、クリック、ドラッグ、ホイール | 何も起こらない | R11.2 |
| `mouse=a` で、文字をクリック | カーソルが、クリックした文字に動く | R11.1, R11.3 |
| `mouse=a` で、ダブルクリックとトリプルクリック | 単語と行を選ぶ | R11.7 |
| `mouse=a` で、文字をドラッグし、そのままウィンドウの外まで動かす | Visual モードで、ドラッグした範囲を選ぶ。ウィンドウの外では、grid の端のセルまで選ぶ | R11.1, R11.3, R11.4 |
| `mouse=a` で、右ボタンと中ボタンを押す | nvim の既定の動作になる。右ボタンでは、grid の中にメニューが出る | R11.1 |
| `mouse=a` で、Ctrl を押して左クリック | `<C-LeftMouse>` の動作になる。右ボタンのメニューは出ない | R11.1, R11.6 |
| `mouse=a` で、マウスのホイールを 1 目盛りずつ上下に回す | 1 目盛りで、`mousescroll` の行の数だけスクロールする。向きは、ほかのアプリと同じである | R11.5 |
| `mouse=a` で、トラックパッドを 2 本指で上下左右に動かし、弾いて離す | 指の動きに合わせてスクロールし、離した後も慣性で少し続く。向きは、ナチュラルスクロールの設定に合う。縦に動かすとき、`nowrap` のバッファは横にスクロールしない | R11.5 |
| `mouse=a` と `mousemoveevent` で、`<MouseMove>` に対応付けを作り、ポインタを動かす | セルが変わるたびに、対応付けが動く。`nomousemoveevent` では動かない | R11.4 |
| ほかのアプリを前面にして、GUI のウィンドウの文字をクリック | GUI が前面に出る。カーソルは動かない | R11.8 |
| `mouse=a` で、ほかのアプリを前面にしたまま、GUI のウィンドウの上でホイールを回す | GUI のウィンドウがスクロールする。GUI は前面に出ない | R11.5 |
| URL の上で右クリックし、メニューの「Open in web browser」を選ぶ | 既定のブラウザで URL が開く | R11.1 |
| [spec.md のリンク](spec.md#リンク-r119) の init.lua で、`:terminal` の Claude Code の下の欄の `PR #N` を Cmd+クリック | 既定のブラウザで PR のページが開く。terminal モードのまま残る | R11.9 |
| 同じ init.lua で、`:terminal` に出たただの URL を Cmd+クリック | 既定のブラウザで URL が開く。normal モードに移る | R11.1, R11.6 |
| `mouse=a` の insert で、かなモードの `ka` で preedit を出し、別の行をクリック | preedit は、新しいカーソルの位置に移る。確定すると、その位置に入る | R4.3 |

次の項目は、markdown の見出しに倍率の印を付けるプラグインを使う。参照のプラグインは、別のリポジトリ [gitusp/markdown-style.nvim](https://github.com/gitusp/markdown-style.nvim) にある。`guifont` と `linespace` は普段の値にする。

| 操作 | 期待する結果 | 要件 |
|---|---|---|
| H1 から H6 と本文を持つ markdown のファイルを開く | 見出しが、印の倍率の大きさで描かれる | R9.2 |
| normal と insert で、カーソルを見出しの文字に置く | カーソルは文字の大きさで、2 行の高さで描かれる | R9.7 |
| 見出しを Visual で選び、見出しの語を `/` で検索する | 選んだ色と検索の色が、文字の間で途切れない | R9.6 |
| 見出しの末尾で `<C-n>` | 補完のメニューが見出しの文字の行の下に出る。メニューが拡大した文字に重なる列では、メニューが手前に描かれる | R9.4 |
| 見出しのすぐ上の本文の行で `<C-n>` | 補完のメニューが見出しの文字の行と予約行に重なり、重なった列の見出しを覆う | R9.4 |
| 見出しのすぐ上の本文の行で、列を変えて何度か `<C-n>` | メニューの左端の列は、見出しの文字に覆われない | R9.4 |
| H1 の見出しの文字に normal で `Block` のカーソルを置き、`:lua vim.api.nvim_open_win(vim.api.nvim_create_buf(false, true), false, {relative = "cursor", row = 0, col = 1, width = 3, height = 1, style = "minimal"})` | float が、見出しのカーソルより手前に描かれる。文字の行では、カーソルの右半分が float に隠れる | R9.4 |
| 見出しの中で、かなモードの `Kanji` から変換 | preedit が見出しの大きさで、カーソルの位置に出る。候補ウィンドウは見出しの下に出る | R9.8, R9.9 |
| 見出しの末尾を右端の近くに置き、`Kanji` から変換 | preedit は左にずれ、右隣のカーソルが grid に収まる | R9.8 |
| 窓より広い見出しを開き、窓の幅を変える | 折り返した見出しの各行が、大きいまま切れずに描かれる | R9.2 |
| 見出しの文字の行を窓の最後の行に置き、予約行を窓の下に出す | 見出しは文字の行の中で切れて描かれ、文字の上の部分だけが見える。下の行に重ならない | R9.3 |
| H2 の見出しの文字の行を窓の最後の行に置き、予約行を窓の下に出す。insert で、カーソルを見出しの行の 2 つ目の `#` に置き、かなモードの `Kanji` から変換 | カーソルは preedit の中に 1 つだけ見える。preedit の左に、フレームのカーソルが残らない | R4.3 |
| `set showbreak=> breakindent` で、窓より広い見出しを開く | showbreak の文字は 1 倍で描かれ、見出しの文字は切れない | R9.2 |
| `setlocal spell` で、見出しに綴りの誤りを書く | 波線が見出しの大きさで、誤りの語の下に引かれる | R9.2 |
| H5 と H6 を見る | 文字が本文より小さく、各文字が自分のセルの中央に描かれる。字の間の広がりが読みにくくないかを見て、[D52](decisions.md#d52-本文より小さい文字はその文字のセルの中に小さく描く) に記録する | R9.11 |
| H5 と H6 の文字に、normal で `Block` のカーソルを置く | カーソルは 1 セルの大きさで、中の文字は小さいまま描かれる | R9.11 |
| `mouse=a` で、H1 の見出しの文字の右半分と、その文字の下の予約行をクリック | カーソルは、ポインタの下に描いた文字に動く | R11.3 |

予約行のない見出しの preedit は、H2 の行の 2 つ目の `#` で確かめる。1.5 倍のこの文字は、区間の左端がセルの左端から半セル左にある。区間の左端とセルの左端が一致する文字では、フレームのカーソルが残っても、preedit に隠れて見えない。H1 の 2 倍では、どの文字も一致する。

次の項目は、画像を置くプラグインを使う。参照のプラグインは、GUI とは別の公開リポジトリ [gitusp/image-preview.nvim](https://github.com/gitusp/image-preview.nvim) と [gitusp/markdown-style.nvim](https://github.com/gitusp/markdown-style.nvim) である。markdown の中の画像は、markdown-style.nvim が置く。`guifont` と `linespace` は普段の値にし、表示倍率 2 のディスプレイで確かめる。

| 操作 | 期待する結果 | 要件 |
|---|---|---|
| PNG、JPEG、GIF、HEIC、WebP、TIFF、AVIF のファイルを 1 つずつ開く | どれも描かれる。アニメーションの GIF は、最初のフレームで止まる | R10.3, R10.9 |
| 2 ページの PDF を開く | 最初のページだけが、白い背景で描かれる | R10.3, R10.9 |
| SVG とテキストのファイルを、プラグインに load させる | プラグインに `error` の返事が届く。セルは置かれない | R10.3, R10.9 |
| 同じ画素の 72 DPI と 144 DPI の PNG を開く | 144 DPI の画像は、72 DPI の画像の半分の大きさで描かれる | R10.7 |
| macOS のスクリーンショットを、それより広い窓で開く | 撮った画面と同じ大きさで描かれ、ぼけない | R10.7 |
| 窓より広い、文字を含む画像を開く | 窓の文字の幅に縮めて描かれ、文字が読める | R10.7, R10.8 |
| 窓より背の高い画像を開き、`:split` する | 置き場所の幅に縮めて、縦横の比を保って描かれる。`:split` の後も、プラグインが各窓に置き直した置き場所に合わせて描かれる | R10.7 |
| EXIF の向きが 90 度回転の JPEG を開く | 正しい向きで描かれる | R10.9 |
| 長いほうの辺が 16384 ピクセルより長い画像を開く | 縮めて描かれる | R10.9 |
| 大きな画像を load させた直後から、キーを打ち続ける | 読み終えるまでの間も、画面とキー入力は止まらない | R10.11 |
| markdown の中の画像を、`<C-e>` と `<C-y>` で窓の上端と下端にかける | 切れた画像も、見える部分が正しい位置に描かれる。セルの境目に継ぎ目は見えない | R10.7 |
| 画像の上に float を開く | float が手前に描かれ、float の外の部分は画像のまま描かれる | R10.7 |
| 同じ markdown を `:vsplit` で幅の違う 2 つの窓に開く | 各窓に、その窓の幅に合わせた画像が 1 つずつ描かれる | R10.7 |
| 窓より狭い画像を描いたまま、`guifont` の大きさを変える | プラグインが置き直した後、画像は前と同じ大きさで描かれる | R10.2 |
| 表示倍率の違うディスプレイに窓を移す | プラグインが置き直した後、画像は自然な大きさで描かれる | R10.2 |
| `:lua` で、画像のセルを置いたまま、その id を unload させる | 画像のセルは、背景だけになる | R10.4, R10.10 |
| `:lua` で、印の付いた virt_lines に、結合文字が 7 つの文字列を置く | そのセルは、背景だけになる。結合文字は描かれない | R10.10 |

## 速さの測定

R7 の予算は、`crates/app` を作った後で測る。測る項目は、nvim の最初の `flush` から最初のフレームまでの時間、GPU の初期化時間、キーを押してから画面が変わるまでの時間である。測るときは、回数、ばらつき、何が時間を決めているかを数字と一緒に記録する。R7.1 と R7.2 の結果は [D16](decisions.md#d16-起動の速さ-r71-r72) にある。
