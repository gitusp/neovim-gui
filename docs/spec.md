# 仕様

この文書は GUI の構成、データの形、規則を定める。各節の見出しの横にある ID は [requirements.md](requirements.md) の要件を指す。

## 全体構成

GUI は 2 つの crate からなる。

- `crates/core` は AppKit と Metal に依存しない純粋なロジックを持つ。nvim との msgpack-rpc の変換、redraw の適用、キーの変換、IME の扱い、`guifont` の解釈、レイアウトの計算がここにある。ゴールデンテストはこの crate の公開 API だけを使う。
- `crates/app` は AppKit、Metal、CoreText、プロセス起動を持つ。core の結果を画面とキーボードにつなぐ。今あるのは、nvim の起動と接続、ウィンドウ、フォントの読み込み、描画、キー入力と IME、ファイルを開く Apple Event である。

### スレッド (R2.5, R2.6)

| スレッド | 仕事 | 書き換える状態 |
|---|---|---|
| main | AppKit のイベント、`Ui` と `Input` の更新、描画 | `Ui`, `Input`, 描画の資源 |
| reader | nvim の stdout を読み、バイト列を main に渡す。nvim のプロセスが終わったら、main に知らせる | なし |
| writer | main が `rpc::encode` と `rpc::encode_error` で作ったバイト列を nvim の stdin に書く | なし |
| GPU | 起動時に Metal の device、command queue、pipeline を作り、main に渡して終わる | なし |

reader は読んだバイト列を加工せずに main へ渡す。main がまだ受け取っていないバイト列があれば、reader は新しいバイト列をその後ろに足し、main へのブロックを増やさない。main はブロックを扱うとき、それまでに届いたバイト列をすべて受け取る。

main は受け取ったバイト列を `rpc::Decoder` に渡し、出てきたメッセージを 1 つずつ次の順に扱う。

1. `GetApiInfo` への返事なら、`InstallCmdtypeHook` を送る。
2. 最後に送った `UiAttach` か `TryResize` への返事なら、返事が届いたことを覚える ([描く flush](#描く-flush-r47))。
3. nvim からの要求なら、エラーで返事をする ([メッセージの形](#メッセージの形-r23))。それ以外のメッセージは `Ui::handle` に渡す。
4. `Ui::mode` と `Ui::cmdtype` を `Input::set_mode` と `Input::set_cmdtype` に渡し、返った効果を溜める。値が前と同じなら、どちらも効果を返さない。
5. `Ui::handle` が true を返したら、[nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65) の規則で、`TryResize` を送り直すかどうかを決める。描かない `flush` でも決める。
6. そのメッセージが、手元のメッセージのうち `ui::flushes` が true になる最後のものなら、[描く flush](#描く-flush-r47) の規則に従って描画する。手元に後の `flush` があれば、描かない。

手元の最後の `flush` では、main は手順 6 の前に、溜めた効果を起きた順に実行する。その `flush` より後のメッセージの効果は、それらをすべて扱った後に実行する。手元に `flush` がなければ、すべてのメッセージを扱った後に実行する。

main は `flush` のたびには描かない。nvim は、`jobwait()` で待つ間に 1 秒あたり約 870 回 `flush` を送る。1 回の描画は `nextDrawable` で待つので、すべての `flush` を描くと、main の遅れが溜まり続ける。その間、キーも画面も止まる ([D27](decisions.md#d27-手元の最後の-flush-だけを描く))。

状態を書き換えるのは main だけである。reader とバイト列を受け渡すところだけにロックを使う。

`Input` はメッセージの後の `Ui::mode` だけを見るので、1 つの通知に `mode_change` が 2 つ以上あると、途中のモードは `Input` に届かない。golden の記録には、そのような通知はなかった ([D13](decisions.md#d13-flush-は-redraw-の通知の最後に来る))。

GUI は、nvim のプロセスが終わったら終了する (R1.4)。nvim のプロセスとは、GUI が起動した shell のプロセスである。shell は nvim を `exec` するので、同じプロセスが nvim になる。GUI は stdout の終わりを待たない。login shell の設定が起こした背景のジョブは、nvim の stdout になる pipe を fd 4 として受け継ぐ。そのため、nvim が終わっても stdout が閉じないことがある ([D28](decisions.md#d28-gui-は-nvim-のプロセスが終わったら終わる))。

reader は kqueue で、stdout に読めるバイト列があることと、nvim のプロセスが終わったことを待つ。プロセスが終わったら、reader はその時点で pipe にあるバイト列を読んで main に渡し、それから終了を main に知らせる。stdout の終わりを先に読んだときは、プロセスが終わるのを待ってから知らせる。どちらの場合も、終了の知らせは 1 回だけ届き、その後に届くものはない。終了の知らせは、プロセスの終了状態を持つ。main は終了の知らせを受けたら、GUI を終了する。`GetApiInfo` の返事が届いていれば、GUI の終了コードは、nvim の終了コードに関係なく 0 である。返事が届く前に終わったときは、[起動できないとき](#起動できないとき-r19) の扱いで終わる。

### 起動の順序 (R1.1, R1.2, R1.8, R1.9, R4.7)

1. `$SHELL -lc 'exec nvim --embed <&3 >&4 3<&- 4>&-'` で nvim を起動する。GUI の起動引数は、このスクリプトに入れない (R1.3、[D40](decisions.md#d40-gui-の起動引数を-nvim-に渡さない))。テストが `run_inactive` に渡す引数だけは、`--embed` の後ろに入れる。各引数は `'` で囲み、引数の中の `'` は `'\''` と、`\` は `'\\'` と書く。単一引用符の中に `'` と `\` を残さないので、POSIX shell と fish は、引数を同じバイト列として読む。fish は、単一引用符の中でも `\\` と `\'` をエスケープとして読むからである ([D39](decisions.md#d39-fish-でも引数を変えずに渡す))。引数は UTF-8 でなくてもよい。GUI は引数のバイト列を変えずに渡す。`SHELL` が設定されていないか空なら、GUI は shell を推測せず、[起動できないとき](#起動できないとき-r19) の扱いで終わる。`SHELL` のパスの最後の要素が `csh` か `tcsh` なら、GUI は nvim を起動せず、同じ扱いで終わる。csh と tcsh は `-l` を `-c` と一緒に受け付けず、単一引用符の中の `!` と改行の扱いも POSIX shell と違うからである ([D29](decisions.md#d29-csh-と-tcsh-には対応しない))。GUI は、nvim の stdin と stdout にする pipe を 1 つずつ作る。shell は、stdin にする pipe を fd 3 で、stdout にする pipe を fd 4 で受け取る。`exec` の後ろのリダイレクトが、fd 3 と fd 4 を nvim の stdin と stdout に移し、nvim には fd 3 と fd 4 を残さない。shell 自身の stdin は `/dev/null` で、stdout は GUI の標準エラーである。そのため、login shell の設定が stdout に書いたバイト列は、GUI の標準エラーに出る。stdin を読む設定は、GUI の要求ではなく、stdin の終わりを読む ([D34](decisions.md#d34-nvim-との-pipe-は-shell-の-fd-3-と-fd-4-で渡す))。nvim と shell の標準エラーは、GUI の標準エラーをそのまま使う。nvim は GUI と同じ作業ディレクトリで起動する。ただし、GUI の作業ディレクトリが `/` なら、nvim は `HOME` のディレクトリで起動する (R1.8)。Dock、Finder、`open` は、アプリを `/` で起動するからである。`HOME` が設定されていないか空なら、`/` のままにする。GUI の作業ディレクトリが消えていて読めないときは、`/` と同じに扱う。
2. NSWindow を作り、保存されたフレームを読み込む。ウィンドウはまだ表示しない。[起動時のフォント](#guifont-の書式-r51)、ウィンドウの内側の大きさ、表示倍率から `cols` と `rows` を計算し、`SetClientInfo`、`UiAttach`、`GetApiInfo` を続けて送る。`SetClientInfo` を最初に送るのは、nvim が `nvim_ui_attach` を受け取るまでユーザーの設定を読まないからである。そのため、プラグインが GUI に要求を送る前に、チャンネルの種類が決まる ([メッセージの形](#メッセージの形-r23)、[D33](decisions.md#d33-gui-のチャンネルの種類は-msgpack-rpc-にする))。`GetApiInfo` の返事が届いたら、`result` の先頭の要素を自分のチャンネル番号とする。その番号で `InstallCmdtypeHook` を送り、[cmdline の種類のフック](#cmdline-の種類) を入れる。要求の中身は [nvim に送る要求](#nvim-に送る要求-r21) にある。
3. nvim の起動を待つ間に、GPU スレッドが Metal の device、command queue、pipeline を作る。shader は起動のたびにソースからコンパイルする。main は手順 1 の直後に GPU スレッドを起動し、最初のフレームを描くときに結果を受け取る。main は手順 2 の AppKit の準備で止まっているので、GPU の準備を main に足さない (R1.2, R7.1)。CAMetalLayer は、手順 2 でウィンドウの内容のビューと一緒に main で作る。
4. `Ui::handle` が true を返したとき、`Ui::guifont` か `Ui::linespace` が今のフォントを作った値と違えば、フォントを読み直し、grid の大きさを計算し直す。大きさが変われば `TryResize` を送る。nvim は attach の後の最初の redraw の通知で `guifont` と `linespace` を送るので、最初の `flush` の時点では両方の値が分かっている ([D8](decisions.md#d8-見た目は-initlua-の-guifont-と-linespace-で決める))。起動の後に値が変わったときも、同じ手順で扱う (R5.3)。
5. 最初に [描く flush](#描く-flush-r47) で、最初のフレームを描き、ウィンドウを表示する。

パイプは、nvim が stdin を読み始めるまで要求を保つ。そのため、手順 2 の要求は nvim の起動を待たずに書ける。

### 起動できないとき (R1.9)

GUI は、nvim を動かせないと分かったら、理由を示してから終了コード 1 で終わる。Dock から起動した GUI の標準エラーは画面に出ないので、理由は標準エラーに書き、NSAlert でも示す。alert を閉じたら終わる。`run_inactive` で起動したときは、alert を出さずに標準エラーにだけ書く。テスト中にアプリを前面に出さないためである ([D17](decisions.md#d17-ctrl-と-cmd-のキーは-performkeyequivalent-で受ける))。

次のときに、この扱いで終わる。

- 起動引数がある。
- `SHELL` が設定されていないか空である。
- `SHELL` が csh か tcsh である。
- shell のプロセスを起動できない。
- shell のプロセスが、`GetApiInfo` の返事を書く前に終わった。login shell の `PATH` に nvim がないときがこれに当たる。テストが `run_inactive` に渡した引数を nvim が受け付けないときも、同じである。

最後の場合の理由には、shell のコマンドと終了状態を書く。コマンドは、ターミナルに貼ればそのまま同じものが動く形で書く。ただし、UTF-8 でないバイトは U+FFFD に置き換えて書く。macOS のファイルシステム (APFS) は UTF-8 でないファイル名を受け付けないので、そのようなバイトを含む引数が既存のファイルを指すことはないからである。コマンドの終わりには `3<&0 4>&1` を付け、ターミナルの stdin と stdout を shell の fd 3 と fd 4 にする。shell と nvim が書いたエラーは、そのコマンドをターミナルで動かせば読める。

GUI は、nvim が動いたかどうかを `GetApiInfo` の返事で判断する。stdout にバイト列が届いたかどうかでは判断しない。`--help` の nvim は、説明を stdout に書いてから、返事をせずに終わるからである。動いた nvim は、`-c qa!` ですぐに終わるときも、`GetApiInfo` に返事をしてから終わる。そのため、動いた nvim が終わったときに alert が出ることはない ([D29](decisions.md#d29-csh-と-tcsh-には対応しない))。例外は `--version` と `--help` で、`--embed` の nvim は返事をせずに終了状態 0 で終わる。このときも alert を出す。

## nvim との接続

### メッセージの形 (R2.3)

nvim と GUI は msgpack-rpc でやりとりする。メッセージは次の 3 つの形をとる。

| 形 | `rpc` の型 | GUI の扱い |
|---|---|---|
| `[0, msgid, method, params]` | `Request`、`Message::Request` | GUI が nvim に送る要求は `rpc::encode` で作る。nvim から届いた要求には、どれにもエラーで返事をする。 |
| `[1, msgid, error, result]` | `Message::Response` | 返事。`GetApiInfo`、`UiAttach`、`TryResize` の返事だけを使う。 |
| `[2, method, params]` | `Message::Notification` | 通知。redraw と `neovim_gui_cmdtype` を `Ui::handle` が扱う。 |

- `rpc::Decoder` は、バイト列がどこで切れていても、メッセージを 1 つずつ返す。
- 上の 3 つの形にならない値は、`rpc::Decoder` が読み捨てる。
- `rpc::Decoder` は、配列と map の入れ子を 64 段まで読む。一番外の配列を 1 段目と数える。65 段目にある配列と map は、中身を読み飛ばして `Nil` にする。メッセージの形は 2 段目までで決まるので、深い値を含むメッセージも上の 3 つの形で届く。理由は [D32](decisions.md#d32-msgpack-の配列と-map-は-64-段まで読む) にある。
- nvim から届いた要求への返事は、`[1, msgid, "neovim-gui does not handle requests", nil]` である。msgid は要求のものを使う。返事は `rpc::encode_error` で作る。プラグインが `rpcrequest` で GUI のチャンネルに要求を送ると、nvim は返事が届くまで入力を処理しない。返事を受け取った `rpcrequest` は、この文字列を含むエラーになる。その後、nvim は入力の処理を続ける。
- nvim は、要求への返事を待つ間も、GUI から届いた要求を処理する。その処理の中でプラグインがまた `rpcrequest` を送ると、nvim が返事を待つ要求は 2 つになる。チャンネルの種類が `msgpack-rpc` でなければ、nvim は最後に送った要求への返事だけを受け付ける。ほかの返事が届くと、nvim はチャンネルを閉じて終了する。後に届いた要求から返事をしても、nvim が 2 つの返事を 1 回の読み取りで読めば、同じく終了する。nvim が内側の要求を待ち終えたかどうかは、GUI からは見えない。そこで GUI は、起動時に `SetClientInfo` で、チャンネルの種類を `msgpack-rpc` にする。この種類のチャンネルからは、nvim は待っているどの要求への返事も受け付ける。GUI は要求に、届いた順に返事をする。理由は [D33](decisions.md#d33-gui-のチャンネルの種類は-msgpack-rpc-にする) にある。
- msgid は、GUI が 1 から順に 1 ずつ増やす。`rpc::encode` は msgid を引数で受け取り、数えるのは呼び出し側である。
- `rpc::encode` は、各値を msgpack の最も短い形で書く。map のキーは、下の表に書いた順に並べる。`golden.py` の packer も同じ規則で書くので、同じ要求はバイト単位で一致する。

### nvim に送る要求 (R2.1)

GUI が送る要求は、次の 9 つだけである。`rpc::Request` の値ごとに、メソッドと引数が決まる。

| `Request` | メソッドと引数 | 送るとき |
|---|---|---|
| `SetClientInfo` | `nvim_set_client_info("neovim-gui", {}, "msgpack-rpc", {}, {})` | 起動。最初の要求 |
| `UiAttach { cols, rows }` | `nvim_ui_attach(cols, rows, {ext_linegrid = true, rgb = true})` | 起動 |
| `GetApiInfo` | `nvim_get_api_info()` | 起動 |
| `InstallCmdtypeHook { channel }` | `nvim_exec_lua(code, [channel])`。`code` は `crates/core/src/cmdtype_hook.lua` の中身 | 起動。`GetApiInfo` の返事の後 |
| `TryResize { cols, rows }` | `nvim_ui_try_resize(cols, rows)` | ウィンドウとフォントから計算した大きさが変わったとき。nvim が grid の大きさを自分で変えたとき ([nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65)) |
| `Input(keys)` | `nvim_input(keys)` | `Input` が `Effect::Send` を返したとき |
| `Command(command)` | `nvim_command(command)` | 閉じる操作か終了の要求で `confirm qa` を実行するとき |
| `SetFocus(gained)` | `nvim_ui_set_focus(gained)` | ウィンドウが key になったとき (true) と、key でなくなったとき (false) |
| `Open(paths)` | `nvim_exec_lua(code, [paths])`。`code` は `crates/core/src/open.lua` の中身。`paths` は文字列の配列 | AppKit が `application:openURLs:` でファイルを渡したとき ([ファイルを開く](#ファイルを開く-r8)) |

GUI は、返事を待って止まることはない。`GetApiInfo` の返事が届いたら、`InstallCmdtypeHook` を送る。`UiAttach` と `TryResize` の返事は、[描く flush](#描く-flush-r47) を決めるのに使う。

### 対応する redraw イベント (R2.4)

nvim は `[2, "redraw", [[name, args…], …]]` の形で通知を送る。1 つの name に複数の args が続くことがある。GUI は次のイベントを扱う。

| イベント | GUI の動作 |
|---|---|
| `grid_resize grid width height` | grid の大きさを変える。範囲内のセルは残し、新しいセルは空白にする。 |
| `grid_clear grid` | すべてのセルを空白と hl 0 にする。 |
| `grid_line grid row col_start cells wrap` | `cells` の各要素 `[text, hl_id?, repeat?]` を `col_start` から順に書く。`hl_id` がなければ、同じイベント内の直前のセルの値を使う。`repeat` がなければ 1。`wrap` は無視する。 |
| `grid_scroll grid top bot left right rows cols` | 範囲 `[top, bot) × [left, right)` の中身を `rows` 行だけ動かす。`rows > 0` なら上へ、`rows < 0` なら下へ動かす。空いたセルは変えない。nvim が後で `grid_line` を送る。 |
| `grid_cursor_goto grid row col` | カーソルを動かす。 |
| `default_colors_set rgb_fg rgb_bg rgb_sp cterm_fg cterm_bg` | 既定の色を変える。 |
| `hl_attr_define id rgb_attr cterm_attr info` | `rgb_attr` を hl の表に入れる。`cterm_attr` と `info` は無視する。 |
| `mode_info_set enabled mode_info` | カーソルの形の表を入れ替える。 |
| `mode_change mode mode_idx` | 現在のモードと `mode_idx` を変える。`Input` への伝え方は [スレッド](#スレッド-r25-r26) にある。 |
| `option_set name value` | `guifont` と `linespace` を覚える。ほかは無視する。 |
| `set_title title` | ウィンドウのタイトルを変える。 |
| `busy_start`, `busy_stop` | カーソルを隠す、表示する。 |
| `flush` | `Ui::handle` が true を返す。GUI は、手元の最後の `flush` を描く ([スレッド](#スレッド-r25-r26))。 |

grid の番号は `ext_multigrid` を使わないので常に 1 である。ほかのイベントは無視する。

`grid_line` と `grid_scroll` のうち、grid の外を指す部分は無視する。`grid_line` の行が grid の外なら、何も書かない。右の端を越えるセルは書かない。`grid_scroll` は、範囲のうち grid の中の部分だけを動かす。

全角文字の幅は、nvim が `grid_line` で右半分のセルを空文字列にして伝える。GUI はその幅で描くので (R4.2)、`ambiwidth` と `emoji` は覚えない。

redraw のほかに、GUI はフックが送る通知 `[2, "neovim_gui_cmdtype", [cmdtype]]` を扱う。`cmdtype` を覚える。ほかの通知は無視する。

### UI の状態

```rust
struct Ui {
	grid: Grid,
	hl: Vec<HlAttr>,
	default_colors: (u32, u32, u32),
	cursor: (u16, u16),
	busy: bool,
	mode: String,
	mode_idx: usize,
	cmdtype: String,
	cursor_style_enabled: bool,
	mode_info: Vec<ModeInfo>,
	guifont: String,
	linespace: i64,
	title: String,
}

struct Grid {
	cols: u16,
	rows: u16,
	cells: Vec<Cell>,
}

struct Cell {
	text: CellText,
	hl: u32,
}

struct ModeInfo {
	shape: CursorShape,
	attr_id: u32,
}

enum CursorShape {
	Block,
	Horizontal(u8),
	Vertical(u8),
}
```

- `cells` は行優先で並べる。
- 全角文字の右半分のセルは、`text` が空文字列になる。nvim の `grid_line` も `screenstring()` も、右半分を空文字列で表す。
- `CellText` は 1 つの書記素を持つ。31 バイトまでを、ヒープを使わずに持つ。nvim は、1 つのセルの文字列を 31 バイトまでしか送らない。nvim 0.12.6 で、33 から 81 バイトの書記素を 4 つ送り、1 回確かめた。届いた文字列は 30 か 31 バイトだった。それより長い文字列が届いたら、31 バイト以内の最後の文字の境界で切る。
- `hl` は `hl_attr_define` の id で、`hl` の表を直接引く。
- `mode_info` は `mode_info_set` の表で、`mode_idx` は最後の `mode_change` の `mode_idx` である。`mode_idx` で `mode_info` を引いた要素が、今のカーソルの形になる。
- `mode_info_set` の各要素から読むのは、`cursor_shape`、`cell_percentage`、`attr_id` だけである。`cursor_shape` が `horizontal` なら `Horizontal(cell_percentage)`、`vertical` なら `Vertical(cell_percentage)`、それ以外とキーがない場合は `Block` にする。`attr_id` がなければ 0 にする。
- 点滅の設定 (`blinkwait`、`blinkon`、`blinkoff`) は読まない。カーソルは点滅しない。点滅は [やらないこと](philosophy.md#やらないこと) のカーソルのアニメーションに当たる。
- `cursor_style_enabled` は `mode_info_set` の最初の引数である。false なら、nvim はカーソルの形を UI に任せる。GUI はそのとき `Block` を使う。
- `attr_id` が 0 なら、カーソルはその下のセルの色を入れ替えて描く。0 でなければ、`hl` の表のその id の色で描く。

## キー入力

### ルート表 (R3.1, R3.2, R3.10, R3.14)

キーごとに、nvim の最新のモード名、cmdline の種類、修飾キーで経路を決める。GUI は入力ソースを切り替えない。経路だけを決める。

| モード名 | cmdline の種類 | 修飾キーが Shift と Ctrl だけ | Option か Cmd を含む |
|---|---|---|---|
| `insert`, `showmatch` | 問わない | IME | 生 |
| `cmdline_normal`, `cmdline_insert`, `cmdline_replace` | `/`, `?`, `@` | IME | 生 |
| `cmdline_normal`, `cmdline_insert`, `cmdline_replace` | 上記以外。空文字列も含む | 生 | 生 |
| `terminal` | 問わない | IME | 生 |
| 上記以外 | 問わない | 生 | 生 |

- 上記以外には `normal`、`visual`、`operator`、`replace`、`more` のほか、未知のモード名も含まれる。`r` の後の 1 文字は `replace` になるので、生のキーとして送る。
- insert で `<C-o>` を押すと、モードは `normal` になり、1 つのコマンドの後で `insert` に戻る。その間のキーは生で送る。IME の状態は変わらない。
- `:` のコマンドラインは生のキーで打つので、IME がかなモードのままでも `:w` が打てる。`/`、`?`、`input()` は IME を通すので、日本語を入力できる。
- `confirm qa` の問い合わせも生のキーで受けるので、IME がかなモードのままでも `y`、`n`、`c` で答えられる。
- cmdline を出てから `mode_change` が届くまでの間は、モード名が cmdline のままで、種類が空文字列になる。その間のキーは生で送るので、`:` のコマンドを実行している間に打ったキーは IME に渡らない ([D7](decisions.md#cmdline-を出てから-mode_change-が届くまで))。
- 表で IME になるキーでも、preedit がないときの `<Esc>` (keyCode 0x35) は生で送る。修飾キーは問わない。macSKK が `insertText` で確定する ESC は、ビューに届かないからである ([D22](decisions.md#d22-preedit-のない-esc-は-ime-に通さない))。preedit があるときの `<Esc>` は IME に通し、未確定の文字列の扱いを IME に任せる。

### cmdline の種類

`mode_change` は `:` でも `/` でも `cmdline_normal` になるので、モード名だけでは cmdline の種類が分からない。GUI は attach の後に、`crates/core/src/cmdtype_hook.lua` を `nvim_exec_lua` で nvim に入れる。引数は GUI のチャンネル番号である。

```lua
local chan = ...
local group = vim.api.nvim_create_augroup("neovim_gui", {})
local stack = {}
vim.api.nvim_create_autocmd("CmdlineEnter", {
	group = group,
	callback = function()
		stack[#stack + 1] = vim.v.event.cmdtype
		vim.rpcnotify(chan, "neovim_gui_cmdtype", stack[#stack])
	end,
})
vim.api.nvim_create_autocmd("CmdlineLeave", {
	group = group,
	callback = function()
		stack[#stack] = nil
		vim.rpcnotify(chan, "neovim_gui_cmdtype", stack[#stack] or "")
	end,
})
```

- 通知は、同じ操作の `mode_change` より前に届く。`:`、`/`、`?`、`<C-o>:`、`input()` で確認した。
- `<C-r>=` のように cmdline の中で別の cmdline に入ると、通知は内側の種類を送り、出ると外側の種類に戻す。
- nvim は、コマンドを実行する前に `CmdlineLeave` を起こす。フックはそこで種類を空文字列にして知らせる。`mode_change` は、nvim が次に `flush` するまで届かない。その間、モード名は cmdline のままで、種類は空文字列である ([D7](decisions.md#cmdline-を出てから-mode_change-が届くまで))。
- フックが入る前に cmdline に入った場合も、種類は空文字列である。どちらの場合も、生のキーで送る。

| 種類 | 意味 | 経路 |
|---|---|---|
| `:` | Ex コマンド | 生 |
| `=` | 式レジスタ | 生 |
| `>` | デバッグモード | 生 |
| `/`, `?` | 検索 | IME |
| `@` | `input()` | IME |
| `-` | `:insert` と `:append`。`confirm qa` などの `:confirm` と `confirm()` の問い合わせ | 生 |
| 空文字列 | cmdline を出てから `mode_change` が届くまでの間。フックが入る前の cmdline | 生 |

- nvim 0.12.6 では、`confirm qa` の問い合わせも種類が `-` になる。AppKit テストと、redraw のゴールデンの `confirm` シナリオで確かめる。
- `confirm()` の問い合わせも、種類が `-` になる。nvim 0.12.6 で 1 回確かめた。
- 問い合わせに答えるキーは生で届く。かなモードの macSKK でも、`y`、`n`、`c` で答えられる。
- その代わり、`:insert` と `:append` では日本語を入力できない ([D7](decisions.md#d7--は生のキー検索は-ime-を通し入力ソースは切り替えない))。

### IME を通すときの扱い (R3.4–R3.8)

IME を通すキーでは、`interpretKeyEvents` を呼ぶ前に `Disposition` を `Untouched` にする。callback が `Disposition` を書き換え、呼び出しが戻った後の値で残りの動作を決める。

```rust
enum Disposition {
	Untouched,
	Acted,
	Continue,
}
```

| callback | `Disposition` | 効果 |
|---|---|---|
| `insertText(s)` | `Acted` | `s` が空でなければ、`<` を `<lt>` にして送る。制御文字は取り除かない ([D20](decisions.md#d20-inserttext-の制御文字は取り除かない))。preedit があれば消す。`s` が空でなければ、画面の preedit は次の flush のフレームで消す (R4.9)。 |
| `setMarkedText(s, selected)` | `Acted` | `s` から制御文字を除く。空なら、preedit があれば消す。空でなければ preedit を `s` にし、カーソル位置を `selected` の終わり (`location + length`) にする (R4.8、[D23](decisions.md#d23-preedit-のカーソルは選んだ範囲の終わりに置く))。位置は UTF-16 単位で、`s` の長さを超えないように切り詰める。 |
| `unmarkText` | `Acted` | preedit があれば消す。 |
| `doCommandBySelector(sel)` | `Continue` | なし。 |

`interpretKeyEvents` が戻った後の動作は次のとおり。

| 最後の `Disposition` | 動作 |
|---|---|
| `Untouched` | 何もしない。IME がキーを消費した。 |
| `Acted` | 何もしない。callback で処理済み。 |
| `Continue` | 元のキーを生のキーとして変換して送る。 |

`insertText` の後に `doCommandBySelector` が呼ばれたら、確定した文字列と元のキーの両方を送る。どちらを送るかは IME が決める。

`mode_change` か cmdline の種類の変化で経路が IME から生に変わったとき、preedit が残っていれば、`NSTextInputContext.discardMarkedText()` を呼び、preedit を消す。画面の preedit は次の flush のフレームで消す (R4.9)。

### キーイベントの受け方

- ウィンドウの内容のビューが first responder になり、`keyDown:` でキーを受ける。
- `keyDown:` は、NSEvent の `keyCode`、`characters`、`charactersIgnoringModifiers`、修飾キーから `KeyEvent` を作り、`Input::key_down` に渡す。
- `KeyDown::Done` なら、効果を実行する。
- `KeyDown::AskIme` なら、`interpretKeyEvents:` を呼ぶ。その間に届いた callback を `Input` に渡し、効果を実行する。`interpretKeyEvents:` が戻ったら、`Input::finish_ime` を呼び、効果を実行する。
- `Effect::Send(s)` は `Input(s)` を送る。`Preedit` と `ClearPreedit` は preedit を変え、[描き直す](#preedit-r43-r48-r49)。`ClearPreeditAtFlush` は preedit を消すが、描き直さない。画面の preedit は、次の flush のフレームで消える。`DiscardMarkedText` は `NSTextInputContext.discardMarkedText()` を呼ぶ。
- AppKit の呼び出しの中から callback が届くので、GUI の状態を借りたまま `interpretKeyEvents:` と `discardMarkedText()` を呼ばない。
- Ctrl か Cmd を含むキーは `performKeyEquivalent:` で受け取り、`keyDown:` と同じ手順で扱い、YES を返す。ほかのキーでは NO を返す。
- AppKit は、key window の Ctrl か Cmd を含むキーを、`keyDown:` より先に `performKeyEquivalent:` に渡す。NO を返すと、Ctrl+Tab と Ctrl+Shift+Tab はキービューの移動に使われ、Ctrl+Esc は `cancel:` になり、どれも `keyDown:` に届かない ([D17](decisions.md#d17-ctrl-と-cmd-のキーは-performkeyequivalent-で受ける))。
- 送るキーがなくても YES を返す。NO を返すと、同じキーが `keyDown:` にも届き、IME を 2 回通る。
- `doCommandBySelector:` は AppKit の既定の動作を呼ばない。既定の動作は、知らない selector でビープを鳴らす。
- `keyUp:` と `flagsChanged:` では何もしない。

### NSTextInputClient (R3.9)

| メソッド | 返す値 |
|---|---|
| `hasMarkedText` | preedit があれば true。 |
| `markedRange` | preedit があれば `(0, preedit の UTF-16 長)`、なければ `NSNotFound`。 |
| `selectedRange` | `NSNotFound`。 |
| `firstRectForCharacterRange` | 範囲を無視し、preedit の開始位置のセルの矩形をスクリーン座標で返す。幅と高さは 1 セル分にする。 |
| `attributedSubstringForProposedRange` | nil。 |
| `characterIndexForPoint` | `NSNotFound`。 |
| `validAttributesForMarkedText` | 空の配列。 |

macSKK は候補ウィンドウの位置を `attributes(forCharacterIndex: 0, lineHeightRectangle:)` で問い合わせる。範囲を無視して preedit の開始位置を返せば、候補は preedit の下に出る。

preedit の開始位置は、preedit の最初の文字のセルである。ふつうは最後に描いたフレームのカーソルのセルで、preedit を左にずらしたときは、ずらした後のセルである ([preedit](#preedit-r43-r48-r49))。preedit がないときと、最後に描いたフレームのカーソルが grid の外で preedit を描かないときは、そのカーソルのセルを使う。まだフレームを描いていなければ、`Ui::cursor` のセルを使う。

### 生のキーの記法 (R3.3)

生のキーは nvim のキー記法にする。結果は、nvim が `getcharstr(-1, {simplify = false})` で受け取り `keytrans()` したときに同じ文字列に戻る形にする。

| 入力 | 送る文字列 |
|---|---|
| 修飾なし、または Shift だけの印字可能な文字 | `characters` の文字。`<` は `<lt>` にする。 |
| Ctrl と英字 | 英字を大文字にする。Shift があれば `S-` を付ける。例は `<C-A>` と `<C-S-A>`。 |
| Ctrl と英字以外 | `charactersIgnoringModifiers` の文字。Shift はその文字に含まれるので `S-` は付けない。例は `<C-;>` と `<C-:>`。 |
| Option と文字 | `charactersIgnoringModifiers` の文字。例は `<M-x>` と `<M-X>`。 |
| Cmd と文字 | `charactersIgnoringModifiers` の文字。例は `<D-s>` と `<D-S>`。 |
| 特殊キー | keycode で決めた名前。Shift があれば `S-` を付ける。例は `<Esc>`、`<S-Tab>`、`<C-CR>`、`<S-F12>`。 |
| 修飾キーだけ、または変換できない文字 | 何も送らない。 |

- 修飾の順序は `M-`、`C-`、`S-`、`D-` にする。例は `<M-C-S-D-A>`。
- 修飾付きの `<` は `lt` と書く。例は `<C-lt>`。
- 修飾付きの `\` と `|` は `Bslash` と `Bar` と書く。例は `<C-Bslash>` と `<M-Bar>`。nvim がこの形で受け取るからである。修飾なしの `\` と `|` はそのまま送る。
- `C-i`、`C-m`、`C-[`、`C-j` は `<C-I>`、`<C-M>`、`<C-[>`、`<C-J>` と送る。nvim はこれらを `<Tab>`、`<CR>`、`<Esc>`、`<NL>` と区別して受け取る。
- テンキーの Enter は `<CR>` と送る。nvim は `<kEnter>` を `<CR>` として受け取る。
- 変換できない文字は、制御文字と、U+F700 から U+F8FF の文字である。上の表で使う文字列に、これらの文字が 1 つでもあれば、何も送らない。
- AppKit は、矢印キーやファンクションキーの `characters` に、U+F700 から U+F8FF の文字を入れる。nvim は、この文字を普通の文字として受け取り、buffer に入れる。そのため、特殊キーの表になく、この範囲の文字を持つキーは、何も送らない。例は、テンキーの Clear である。

特殊キーの keycode は次のとおり。

| keycode | 名前 | keycode | 名前 |
|---|---|---|---|
| `0x24` | `CR` | `0x7B` | `Left` |
| `0x4C` | `CR` | `0x7C` | `Right` |
| `0x30` | `Tab` | `0x7D` | `Down` |
| `0x31` | `Space` | `0x7E` | `Up` |
| `0x33` | `BS` | `0x73` | `Home` |
| `0x35` | `Esc` | `0x77` | `End` |
| `0x75` | `Del` | `0x74` | `PageUp` |
| `0x72` | `Help` | `0x79` | `PageDown` |

F1 から F12 の keycode は `0x7A`、`0x78`、`0x63`、`0x76`、`0x60`、`0x61`、`0x62`、`0x64`、`0x65`、`0x6D`、`0x67`、`0x6F` である。

F13 から F20 の keycode は `0x69`、`0x6B`、`0x71`、`0x6A`、`0x40`、`0x4F`、`0x50`、`0x5A` である。nvim は `<F13>` から `<F20>` をキーとして受け取るので、対応付けに使える。

### IME が確定した文字列の記法 (R3.5)

`insertText` の文字列は、`<` だけを `<lt>` にして送る。ほかの文字はそのまま送る。

- 制御文字もそのまま送る。未確定の文字列がなければ、macSKK は、どの操作にも割り当てていない `<Esc>` を `insertText("\u{1b}")` で確定する。
- nvim は、`nvim_input` で受けた ESC のバイトを `<Esc>` として扱う ([D20](decisions.md#d20-inserttext-の制御文字は取り除かない))。

## 描画 (R4)

- CAMetalLayer にインスタンス描画で描く。1 フレームは、インスタンスの列 1 つを 1 回のインスタンス描画で描く。
- インスタンスは、ピクセルの矩形、atlas の矩形、色、種類を持つ。種類は、単色の矩形、色で塗る atlas の形、色のまま描く atlas の形の 3 つである。
- セルの背景、下線、取り消し線、上線、カーソル、[ブロック要素](#ブロック要素-r410)、[罫線](#罫線-r411)は単色の矩形である。ただし、罫線の弧の曲がった部分は atlas の形である。ほかの文字と波線も atlas の形である。
- インスタンスは、セルの背景、文字、下線と波線と取り消し線と上線、カーソルの矩形、カーソルの中の文字の順に並べる。後のインスタンスが前のインスタンスの上に重なる。深度は使わない。
- フレームは既定の背景色で塗ってから描く。背景色が既定の背景色と同じセルには、背景の矩形を出さない。
- ブロック要素と罫線を除き、文字の形は CoreText でラスタライズし、[atlas](#atlas) に入れる。合字は使わず、shaping もしない。
- grid と preedit のセルの文字が空白 (U+0020) 1 つなら、文字の形を描かない。この文字は atlas のキーにしない。grid のセルの多くは空白なので、空白のたびにキーを探すのを省く。
- 全角文字は、`grid_line` で右側のセルが空文字列になっている場合に、2 セル分の幅で描く。
- 最初は、描く `flush` のたびに全セル分のインスタンスを作り直す。差分だけを描く仕組みは、遅いと測れてから入れる。
- インスタンスの列は、`Ui`、フォントの大きさ、atlas から作る。Metal を呼ばないので、単体テストで確かめられる。
- 最後に作ったインスタンスの列は、次に作るまで残す。preedit は、その列の後に preedit のインスタンスを足して描き直す。`flush` の間の `Ui` は通知の途中の状態かもしれないので、そこから列を作り直さない (R2.2)。
- preedit は描画の最後にカーソル位置へ重ねて描き、下線を付ける。規則は [preedit](#preedit-r43-r48-r49) にある。
- 描く `flush` は [描く flush](#描く-flush-r47) で決める。

### 描く flush (R4.7)

GUI は、大きさを伝える要求として最後に送った `UiAttach` か `TryResize` について、返事が届いたかどうかを覚える。手元の最後の `flush` を扱ったとき、次のどちらかなら描く ([スレッド](#スレッド-r25-r26))。

- `Ui::size` が、最後に送った大きさと一致する。
- 最後に送った大きさの要求の返事が、すでに届いている。

描かない `flush` では、前のフレームを残す。

- nvim は、送った大きさを受け付けないことがある。列は 12 より少なくならない。行の下限は、`cmdheight`、`laststatus`、`showtabline`、ウィンドウの分割で変わる ([D15](decisions.md#d15-nvim-が決めた大きさでも描く))。nvim は返事の後にもう 1 つ `flush` を送るので、GUI はその `flush` から nvim が決めた大きさで描く。
- `:set lines` と `:set columns` でも、nvim は grid の大きさを自分で変える。GUI がその `flush` で大きさを送り直したときは、その `flush` は描かない。回数の上限で送り直さなかったときは、返事がすでに届いているので描く ([nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65))。
- grid がビューより大きければ、はみ出た部分は見えない。
- ウィンドウの最小の大きさでは防がない。行の下限は nvim の状態で変わるので、固定の大きさでは足りないからである。

### セルの位置

- 単位はピクセルである。ピクセル数は、ポイントに表示倍率を掛けた値である。
- セルの幅 `cell_width` は、`guifont` の `wN` に表示倍率を掛け、四捨五入した値である。`wN` がなければ、フォントの `0` の送り幅を使う。
- セルの高さ `cell_height` は、ascent、descent、leading、`linespace` の和に表示倍率を掛け、四捨五入した値である。
- セルの幅と高さは、1 ピクセルより小さくしない。
- どのセルも、同じ幅と同じ高さを持つ。理由は [D41](decisions.md#d41-セルの幅と高さを整数ピクセルにする) にある。
- `hN` はフォントの大きさなので、丸めない。文字の形は、`hN` の大きさのままラスタライズする。
- セル `(row, col)` の左上は `(p + col × cell_width, p + row × cell_height)` である。`p` は余白のピクセル数 `round(6 × 表示倍率)` である。右下は、次の行と次の列のセルの左上である。
- セルの境目はピクセルに揃うので、隣のセルとの間に隙間も重なりもできない。
- `linespace` で足した高さは、半分を文字の上に、残りを下に置く。baseline は、行の上端から `linespace / 2 + ascent` の位置にある。baseline の位置はピクセルに丸める。
- 文字の形は、送り幅の中央がセルの横幅の中央に来るように置く。全角文字では、2 セル分の横幅の中央に合わせる。ずれはピクセルに丸める。
- `wN` がなければ、フォントの送り幅とセルの幅の差は 0.5 ピクセル以下である。そのため、ずれは 0 である。`wN` があるときと、代わりのフォントで描く文字では、ずれが 0 でないことがある。
- 文字の形は、セルからはみ出しても切り取らない。

### ブロック要素 (R4.10)

U+2580 から U+259F のブロック要素は、フォントの字形を使わず、セルを区切った矩形で描く。フォントの字形の大きさはセルの大きさと合わないので、隣り合うブロック要素の間に隙間ができるからである ([D35](decisions.md#d35-ブロック要素はフォントの字形でなく矩形で描く))。

- セルの文字がブロック要素の 1 文字だけなら、この規則で描く。後ろに幅 0 の文字が続くセルは、ほかの文字と同じくフォントの字形で描く。
- 矩形の辺は、セルの幅と高さを 8 等分した位置にある。辺の位置は、セルの左上から `round(長さ × n / 8)` ピクセルの位置である。`round` は小数点以下を四捨五入する。
- セルの境目はピクセルに揃っているので、矩形の辺もピクセルに揃う。隣のセルの矩形との間に、隙間も重なりもできない。同じセルの 2 つの矩形も、同じ式で辺を決めるので、隙間なく接する。
- 矩形の高さは、`linespace` で足した高さを含むセルの高さ全体を 8 等分する。
- 全角文字の左半分なら、2 セル分の横幅を 8 等分する。nvim 0.12.6 は、`ambiwidth=double` のとき、ブロック要素の 32 文字のうち 20 文字を 2 セルで送る。
- bold と italic は形を変えない。
- 矩形は前景色で塗る。`░`、`▒`、`▓` は、セル全体を前景色の不透明度 25%、50%、75% で塗る。下の色とは、文字の形と同じく sRGB の値で重ねる。
- カーソルの `Block` の中と preedit でも、同じ規則で描く。

各文字の矩形は次のとおりである。矩形は `[左, 上, 右, 下]` で、単位はセルの 8 分の 1 である。不透明度を書いていない矩形は 100% で塗る。

| 文字 | 矩形 | 文字 | 矩形 |
|---|---|---|---|
| `▀` U+2580 | `[0, 0, 8, 4]` | `▐` U+2590 | `[4, 0, 8, 8]` |
| `▁` U+2581 | `[0, 7, 8, 8]` | `░` U+2591 | `[0, 0, 8, 8]`、25% |
| `▂` U+2582 | `[0, 6, 8, 8]` | `▒` U+2592 | `[0, 0, 8, 8]`、50% |
| `▃` U+2583 | `[0, 5, 8, 8]` | `▓` U+2593 | `[0, 0, 8, 8]`、75% |
| `▄` U+2584 | `[0, 4, 8, 8]` | `▔` U+2594 | `[0, 0, 8, 1]` |
| `▅` U+2585 | `[0, 3, 8, 8]` | `▕` U+2595 | `[7, 0, 8, 8]` |
| `▆` U+2586 | `[0, 2, 8, 8]` | `▖` U+2596 | `[0, 4, 4, 8]` |
| `▇` U+2587 | `[0, 1, 8, 8]` | `▗` U+2597 | `[4, 4, 8, 8]` |
| `█` U+2588 | `[0, 0, 8, 8]` | `▘` U+2598 | `[0, 0, 4, 4]` |
| `▉` U+2589 | `[0, 0, 7, 8]` | `▙` U+2599 | `[0, 0, 4, 8]`、`[4, 4, 8, 8]` |
| `▊` U+258A | `[0, 0, 6, 8]` | `▚` U+259A | `[0, 0, 4, 4]`、`[4, 4, 8, 8]` |
| `▋` U+258B | `[0, 0, 5, 8]` | `▛` U+259B | `[0, 0, 8, 4]`、`[0, 4, 4, 8]` |
| `▌` U+258C | `[0, 0, 4, 8]` | `▜` U+259C | `[0, 0, 8, 4]`、`[4, 4, 8, 8]` |
| `▍` U+258D | `[0, 0, 3, 8]` | `▝` U+259D | `[4, 0, 8, 4]` |
| `▎` U+258E | `[0, 0, 2, 8]` | `▞` U+259E | `[4, 0, 8, 4]`、`[0, 4, 4, 8]` |
| `▏` U+258F | `[0, 0, 1, 8]` | `▟` U+259F | `[4, 0, 8, 8]`、`[0, 4, 4, 8]` |

### 罫線 (R4.11)

U+2500 から U+257F のうち、斜線の `╱` U+2571、`╲` U+2572、`╳` U+2573 を除く 125 文字を、この文書では罫線と呼ぶ。罫線は、フォントの字形を使わず、GUI が決めた太さの線で描く。フォントの字形の大きさはセルの大きさと合わないので、行の境目で縦線が途切れるからである ([D38](decisions.md#d38-罫線はフォントの字形でなく矩形と弧で描く))。

- 斜線は、ほかの文字と同じくフォントの字形で描く。
- セルの文字が罫線の 1 文字だけなら、この規則で描く。後ろに幅 0 の文字が続くセルは、ほかの文字と同じくフォントの字形で描く。
- 全角文字の左半分なら、2 セル分の横幅を 1 つのセルの幅として扱う。nvim 0.12.6 は、`ambiwidth=double` のとき、罫線のうち 109 文字を 2 セルで送る。
- 縦線は、`linespace` で足した高さを含む、セルの高さ全体を通る。
- bold と italic は形を変えない。
- 線は前景色で塗る。
- カーソルの `Block` の中と preedit でも、同じ規則で描く。

線の太さは、フォントの `│` から決める。

- 細線の太さ `t` は、bold と italic なしの書体の `│` U+2502 の字形の幅を、ピクセルに丸めた値である。1 ピクセルより細くしない。
- 字形の幅は、`CTFontGetBoundingRectsForGlyphs` が返す矩形の幅である。フォントに `│` がなければ、CoreText が選んだ代わりのフォントの字形を使う。
- 太線の太さは `2t` である。
- 二重線は、太さ `t` の 2 本の線を、`t` の間隔で並べる。2 本の外側の端の間は `3t` である。

線は、セルの中央の帯を通る。

- 太さ `s` の縦線は、セルの左端から `round((w - s) / 2)` ピクセルの位置から、`s` ピクセルの幅を占める。`w` はセルの幅で、`round` は小数点以下を四捨五入する。この範囲を、太さ `s` の縦の帯と呼ぶ。
- 横線も、セルの上端とセルの高さ `h` から、同じ式で横の帯を決める。
- 二重線の 2 本は、太さ `3t` の帯の、最初の `t` ピクセルと最後の `t` ピクセルである。真ん中の `t` ピクセルは、細線の帯と一致する。
- 帯の位置は、セルの左端か上端と、セルの大きさだけで決まる。そのため、同じ列のセルの縦線と、同じ行のセルの横線は、セルの境目で同じ帯に並び、隙間なくつながる。

罫線は、次の 4 種類に分かれる。

| 種類 | 文字 |
|---|---|
| 細線と太線 | U+2500 から U+2503、U+250C から U+254B、U+2574 から U+257F |
| 破線 | U+2504 から U+250B、U+254C から U+254F |
| 二重線 | U+2550 から U+256C |
| 弧 | U+256D から U+2570 |

細線と太線の文字は、腕でできている。

- 腕は、セルの中央から上、右、下、左へ伸びる線である。腕は細線か太線である。
- どの向きにどの腕があるかは、Unicode の文字名のとおりである。たとえば `┍` U+250D は BOX DRAWINGS DOWN LIGHT AND RIGHT HEAVY で、下に細線の腕、右に太線の腕がある。名前の `VERTICAL` は上と下を、`HORIZONTAL` は左と右を表す。
- 上の腕は、自分の太さの縦の帯を、セルの上端から、中央の横の帯の下端まで占める。下の腕は、中央の横の帯の上端から、セルの下端まで占める。
- 中央の横の帯は、左右の腕のうち太いほうの太さの、横の帯である。左右に腕がなければ、太さ 0 の帯とする。このとき、上の腕はセルの上端から `round(h / 2)` ピクセルの位置までを占める。
- 左と右の腕も、縦と横を入れ替えて同じ規則で決める。
- 同じセルの腕の矩形は、重なってもよい。

破線は、細線か太線を、短い線に分けたものである。

- 線の向きと太さは、文字名の `HORIZONTAL` か `VERTICAL` と、`LIGHT` か `HEAVY` で決まる。
- 短い線の数 `n` は、`DOUBLE DASH` なら 2、`TRIPLE DASH` なら 3、`QUADRUPLE DASH` なら 4 である。
- `k` 番目の短い線 (`k` は 0 から `n - 1`) は、線の向きに、セルの端から `round(長さ × (4k + 1) / 4n)` ピクセルの位置から、`round(長さ × (4k + 3) / 4n)` ピクセルの位置までを占める。長さは、横線ならセルの幅、縦線ならセルの高さである。
- 短い線と隙間の長さは、どちらもセルの長さの `1 / 2n` である。隙間は、セルの境目をまたいでも同じ長さになる。丸めでは 1 ピクセル違うことがある。

二重線の文字は、細線と二重線でできている。

- 各文字の矩形は、下の表で決める。矩形は `[左, 上, 右, 下]` で、各値は次の位置の番号である。
- 横の位置の番号は、0 がセルの左端、1 が太さ `3t` の縦の帯の左端、2 が細線の縦の帯の左端、3 が細線の縦の帯の右端、4 が太さ `3t` の縦の帯の右端、5 がセルの右端である。
- 縦の位置も、上から順に同じように番号を付ける。
- 1 と 2 の間と、3 と 4 の間が、二重線の 2 本である。2 と 3 の間が細線である。

| 文字 | 矩形 | 文字 | 矩形 |
|---|---|---|---|
| `═` U+2550 | `[0, 1, 5, 2]`、`[0, 3, 5, 4]` | `╟` U+255F | `[1, 0, 2, 5]`、`[3, 0, 4, 5]`、`[4, 2, 5, 3]` |
| `║` U+2551 | `[1, 0, 2, 5]`、`[3, 0, 4, 5]` | `╠` U+2560 | `[1, 0, 2, 5]`、`[3, 0, 4, 2]`、`[3, 1, 5, 2]`、`[3, 3, 4, 5]`、`[3, 3, 5, 4]` |
| `╒` U+2552 | `[2, 1, 3, 5]`、`[2, 1, 5, 2]`、`[3, 3, 5, 4]` | `╡` U+2561 | `[2, 0, 3, 5]`、`[0, 1, 2, 2]`、`[0, 3, 2, 4]` |
| `╓` U+2553 | `[1, 2, 5, 3]`、`[1, 2, 2, 5]`、`[3, 3, 4, 5]` | `╢` U+2562 | `[1, 0, 2, 5]`、`[3, 0, 4, 5]`、`[0, 2, 1, 3]` |
| `╔` U+2554 | `[1, 1, 5, 2]`、`[1, 1, 2, 5]`、`[3, 3, 5, 4]`、`[3, 3, 4, 5]` | `╣` U+2563 | `[3, 0, 4, 5]`、`[1, 0, 2, 2]`、`[0, 1, 2, 2]`、`[1, 3, 2, 5]`、`[0, 3, 2, 4]` |
| `╕` U+2555 | `[2, 1, 3, 5]`、`[0, 1, 3, 2]`、`[0, 3, 2, 4]` | `╤` U+2564 | `[0, 1, 5, 2]`、`[0, 3, 5, 4]`、`[2, 4, 3, 5]` |
| `╖` U+2556 | `[0, 2, 4, 3]`、`[3, 2, 4, 5]`、`[1, 3, 2, 5]` | `╥` U+2565 | `[0, 2, 5, 3]`、`[1, 3, 2, 5]`、`[3, 3, 4, 5]` |
| `╗` U+2557 | `[0, 1, 4, 2]`、`[3, 1, 4, 5]`、`[0, 3, 2, 4]`、`[1, 3, 2, 5]` | `╦` U+2566 | `[0, 1, 5, 2]`、`[0, 3, 2, 4]`、`[1, 3, 2, 5]`、`[3, 3, 5, 4]`、`[3, 3, 4, 5]` |
| `╘` U+2558 | `[2, 0, 3, 4]`、`[2, 3, 5, 4]`、`[3, 1, 5, 2]` | `╧` U+2567 | `[0, 1, 5, 2]`、`[0, 3, 5, 4]`、`[2, 0, 3, 1]` |
| `╙` U+2559 | `[1, 2, 5, 3]`、`[1, 0, 2, 3]`、`[3, 0, 4, 2]` | `╨` U+2568 | `[0, 2, 5, 3]`、`[1, 0, 2, 2]`、`[3, 0, 4, 2]` |
| `╚` U+255A | `[1, 0, 2, 4]`、`[1, 3, 5, 4]`、`[3, 0, 4, 2]`、`[3, 1, 5, 2]` | `╩` U+2569 | `[0, 3, 5, 4]`、`[0, 1, 2, 2]`、`[1, 0, 2, 2]`、`[3, 1, 5, 2]`、`[3, 0, 4, 2]` |
| `╛` U+255B | `[2, 0, 3, 4]`、`[0, 3, 3, 4]`、`[0, 1, 2, 2]` | `╪` U+256A | `[0, 1, 5, 2]`、`[0, 3, 5, 4]`、`[2, 0, 3, 5]` |
| `╜` U+255C | `[0, 2, 4, 3]`、`[3, 0, 4, 3]`、`[1, 0, 2, 2]` | `╫` U+256B | `[1, 0, 2, 5]`、`[3, 0, 4, 5]`、`[0, 2, 5, 3]` |
| `╝` U+255D | `[3, 0, 4, 4]`、`[0, 3, 4, 4]`、`[1, 0, 2, 2]`、`[0, 1, 2, 2]` | `╬` U+256C | `[0, 1, 2, 2]`、`[1, 0, 2, 2]`、`[3, 1, 5, 2]`、`[3, 0, 4, 2]`、`[0, 3, 2, 4]`、`[1, 3, 2, 5]`、`[3, 3, 5, 4]`、`[3, 3, 4, 5]` |
| `╞` U+255E | `[2, 0, 3, 5]`、`[3, 1, 5, 2]`、`[3, 3, 5, 4]` | | |


弧は、2 本の細線の腕を、4 分の 1 の円でつなぐ。

- `╭` U+256D は右と下の腕を、`╮` U+256E は左と下の腕を、`╯` U+256F は左と上の腕を、`╰` U+2570 は右と上の腕をつなぐ。
- 曲がった部分は、1 辺が `r` ピクセルの正方形に入る。`r` は、セルの幅と高さのうち小さいほうを 2 で割り、小数点以下を切り捨てた値である。全角文字でも、1 セル分の幅を使う。
- 正方形は、細線の縦の帯と横の帯が交わる位置に、腕と反対の側を合わせて置く。`╭` では、正方形の左上の角が、縦の帯の左端と横の帯の上端に来る。`╮` では右上の角が、`╯` では右下の角が、`╰` では左下の角が、同じように帯の端に来る。
- 曲がった部分の線の中心は、正方形の角のうち 2 本の腕の側の角を中心とする、半径 `r - t / 2` の 4 分の 1 の円である。線の太さは `t` である。
- この線は、正方形の辺で、細線の帯とちょうど同じ範囲を占める。正方形の辺からセルの端までは、細線の帯の矩形で描く。
- 正方形は、どのセルにも入る。細線の帯の左端からセルの右端までと、帯の右端からセルの左端までは、どちらも `r` ピクセル以上あるからである。上下も同じである。
- 曲がった部分の形は、CoreGraphics でアンチエイリアスをかけて描き、[atlas](#atlas) に入れる。形は前景色で塗る。
- 曲がった部分の形が atlas に入らないときは、まっすぐな部分だけを描く。

破線を除く罫線では、セルの辺に届く線は、その向きの腕の帯とちょうど同じ範囲を占める。腕のない向きの辺には、線は届かない。そのため、隣のセルの罫線とは、向かい合う腕の種類が同じなら隙間なくつながる。

### 色 (R4.4, R4.6)

- 前景色は hl の `foreground` である。なければ既定の前景色を使う。背景色も同じ規則で決める。
- `reverse` は、既定の色で埋めた後の前景色と背景色を入れ替える。
- `dim` は、`reverse` を適用した後の前景色を、背景色と半分ずつ混ぜた色に変える。理由は [D25](decisions.md#d25-dim-は前景色と背景色を半分ずつ混ぜて描く) にある。
- 混ぜた色の各成分は、2 色の 8 ビットの値の平均を四捨五入した値である。
- 下線と波線の色は hl の `special` である。なければ前景色を使う。
- 取り消し線と上線の色は前景色である。
- 下線、波線、取り消し線、上線で使う前景色は、`reverse` と `dim` を適用した後の色である。文字を描く色と同じになる。
- 既定の special の色は使わない。nvim の TUI は、`special` がないと下線の色を指定しない。terminal はそのとき前景色で下線を引く。GUI も terminal の中の nvim と同じ見た目にする。
- 色付きの文字 (絵文字) は前景色で塗らず、フォントの色のまま描く。`dim` でも薄くしない。
- grid の外の余白とウィンドウの背景は、既定の背景色で塗る。

### 書体と装飾 (R4.4, R5.4)

- bold と italic の書体は `CTFontCreateCopyWithSymbolicTraits` で探す。見つからなければ合成する。bold は輪郭を太らせ、italic は傾ける。
- bold で italic の書体は、両方を持つ書体、bold の書体、italic の書体の順に探す。見つかった書体にない性質だけを合成する。どれもなければ、両方を合成する。
- 合成する bold は、フォントの大きさの 1/24 の幅の線で、文字の輪郭をなぞる。
- 合成する italic は、baseline から高さ y の点を、右に 0.2 y だけずらす。
- フォントにない文字は、`CTFontCreateForString` で CoreText が選んだフォントで描く。元にするフォントは、その書体のフォントである。合成するかどうかは、書体と同じにする。
- 1 つのセルの文字が複数の文字からなるときは、各文字の形を送り幅の順に並べる。shaping をしないので、絵文字の ZWJ 列と国旗は、部品の形が並ぶ。
- 下線の位置と太さは、`CTFontGetUnderlinePosition` と `CTFontGetUnderlineThickness` に従う。位置は線の中央を表す。太さはピクセルに丸め、1 ピクセルより細くしない。
- 波線は正弦波で、1 周期がセルの幅である。山から谷までの高さは、セルの幅の 1/4 である。中央と線の太さは下線と同じにする。
- 波線は、1 セル分の形を atlas に 1 つだけ入れ、各セルにそのまま描く。どのセルも同じ幅なので、隣のセルの波と途切れずにつながる。
- 取り消し線は、baseline から x-height の半分の高さに、下線と同じ太さで引く。
- 上線は、セルの上端から下へ、下線と同じ太さで引く。
- `conceal` のセルでは、文字を描かない。ブロック要素と罫線も描かない。
- `conceal` のセルでも、背景、下線、波線、取り消し線、上線は描く。WezTerm と同じ描き方である ([D43](decisions.md#conceal))。

### 描かない属性 (R4.4)

`hl_attr_define` の `rgb_attr` には、GUI が描かないキーもある。理由は [D43](decisions.md#描かない属性) にある。

- `blink` は描かない。点滅には、タイマーと定期的な描き直しが要る。点滅はアニメーションなので、[やらないこと](philosophy.md#やらないこと) に当たる。
- `altfont` は描かない。WezTerm、Ghostty、kitty は、どれも元のフォントで描く。
- grid のセルの `blend` は使わない。nvim の TUI も使わない。`winblend` と `pumblend` は、nvim が下の色と混ぜてから送る。`blend` を使うのは、[カーソル](#カーソル-r45-r412) だけである。
- `url` は描かない。リンクはマウスで開くものである。マウス操作は [やらないこと](philosophy.md#やらないこと) に当たる。
- `nocombine` は使わない。nvim の TUI も使わない。
- `fg_indexed` と `bg_indexed` は使わない。nvim の TUI は、このとき RGB の代わりに terminal のパレットの番号を送る。GUI にはパレットがないので、`foreground` と `background` の RGB を使う。

### カーソル (R4.5, R4.12)

- `Ui::busy` が true の間は、カーソルを描かない。
- カーソルの位置が grid の外なら、カーソルを描かない。
- `Ui::cursor_hl` の `blend` が 100 なら、カーソルを描かない。nvim の TUI も、このときカーソルを隠す ([D43](decisions.md#カーソルの-blend))。100 より小さい `blend` は使わない。
- `Block` はセル全体を覆う矩形である。`Vertical(n)` はセルの左端から幅の n % の矩形で、`Horizontal(n)` はセルの下端から高さの n % の矩形である。幅と高さは 1 ピクセルより細くしない。
- カーソルのセルが全角文字の左半分なら、`Block` と `Horizontal` は 2 セル分の幅にする。
- `Ui::cursor_hl` が `None` なら、カーソルの前景色はセルの背景色、カーソルの背景色はセルの前景色である。`Some` なら、その hl から [色](#色-r44-r46) の規則で前景色と背景色を決める。
- 矩形はカーソルの背景色で塗る。`Block` では、その中の文字をカーソルの前景色で描き直す。
- セルの hl が `conceal` なら、`Block` の中の文字は描き直さない。bold と italic と同じく、`Ui::cursor_hl` ではなくセルの hl で決める。

### preedit (R4.3, R4.8, R4.9)

- preedit は、最後に描いたフレームのカーソルのセルから、右へ 1 文字ずつ並べる。
- preedit と、その右隣の 1 セルが grid の右端を超えるなら、preedit 全体を左にずらす。右隣の 1 セルが grid の最後の列に来るまでずらす ([D37](decisions.md#d37-右端に収まらない-preedit-は左にずらす))。
- 右隣の 1 セルは、preedit の末尾のカーソルを置く場所である。
- grid の左端より左にはずらさない。左端から並べても収まらない preedit は、左端から並べる。
- preedit を左にずらしたときは、preedit の右隣のセルも既定の背景色で塗る。カーソルが preedit の末尾にないときに、フレームの通常のカーソルが見えないようにするためである。
- 各文字の幅は、`unicode-width` crate の `UnicodeWidthChar::width` で決める。2 なら 2 セル、1 なら 1 セルを使う。0 の文字は、直前の文字と同じセルに入れる。nvim は preedit を知らないので、grid の全角の規則は使えない。
- 先頭の文字の幅が 0 なら、その文字は 1 セルを使う。
- 文字の形は、grid と同じ atlas から、bold と italic なしで取る。ブロック要素と罫線は、grid と同じ規則で描く。1 つのセルに入れた文字の並びを、1 つのセルの文字として扱う。
- preedit のセルは既定の背景色で塗り、文字を既定の前景色で描き、既定の前景色で下線を引く。
- grid の右端を超える文字は描かない。
- preedit がある間、カーソルは preedit の中の `cursor_utf16` の位置に、今のカーソルの形で描く。カーソルの色は、preedit の前景色と背景色を入れ替えたものである。
- カーソルは、`cursor_utf16` の位置から始まるセルに置く。位置は UTF-16 単位で数える。その位置がセルの文字の途中なら、次のセルに置く。preedit の末尾なら、preedit の右隣のセルに置く。
- カーソルのセルの preedit の文字が 2 セルなら、`Block` と `Horizontal` は 2 セル分の幅にする。
- `Block` では、カーソルのセルの preedit の文字を、カーソルの前景色で描き直す。
- preedit の右隣のカーソルは 1 セル分の幅にする。その下の grid の文字は描き直さないので、`Block` はその文字を隠す。
- 最後に描いたフレームのカーソルが grid の外なら、preedit は描かない。preedit のカーソルは、grid の右端を超えるときと、`Ui::busy` が true のときは描かない。
- 「今のカーソルの形」と `Ui::busy` は、最後に描いたフレームの値である。
- preedit が変わったら、`flush` を待たずに、最後に作ったインスタンスの列に preedit を足して描き直す。
- ただし、`insertText` の確定で preedit が消えたときは描き直さない。確定した文字列は、nvim の次の `flush` で grid に入る。描き直すと、preedit も確定した文字列もないフレームが、それまで見える ([D24](decisions.md#d24-確定した-preedit-は次の-flush-まで描く))。
- 経路が IME から生に変わって preedit を破棄したときも、描き直さない。経路が変わるのは nvim のモードか cmdline の種類が変わったときで、その後には nvim の `flush` が来る。preedit は、その `flush` のフレームで消える ([D36](decisions.md#d36-経路の変化で破棄した-preedit-は次の-flush-まで描く))。

### atlas

- atlas は、2048 × 2048 ピクセルの BGRA8 のテクスチャ 1 枚である。
- キーは「セルの文字、bold、italic」である。値は、atlas の中の矩形、baseline 上のペンの位置から形の左上までのずれ、送り幅、色付きの文字かどうかである。
- 形は、表示倍率に合わせて CGBitmapContext にラスタライズする。色付きでない文字は白で描き、alpha を前景色の濃さに使う。
- ラスタライズでは font smoothing を切る。macOS は、透明な context に白で描く文字を、暗い背景の明るい文字として太らせる。alpha はすべての前景色で使うので、明るい背景の暗い文字も太り、細かい線がつぶれる ([D21](decisions.md#d21-文字の形は-font-smoothing-なしでラスタライズする))。
- 色付きの文字は、`kCTFontTraitColorGlyphs` を持つフォントで描く文字である。
- 罫線の弧の曲がった部分の形は、弧の文字を、bold と italic なしのキーにして入れる。形はフォントを使わず、CoreGraphics で描く ([罫線](#罫線-r411))。
- 波線の形が空の atlas に入らないときと、CGBitmapContext を作れないときは、その形を描かずに続ける。
- 形は棚に詰める。左から順に並べ、横に入らなければ、下に新しい棚を作る。棚の高さは、その棚で一番高い形に合わせる。形の間は 1 ピクセル空ける。
- 形が下の新しい棚にも入らなければ、新しい棚を作らない。作ると、今の棚の残りに入る後の形が入らなくなるからである。
- atlas が一杯になったら、GPU が前のフレームを描き終えるのを待ってから atlas を空にし、そのフレームを作り直す。作り直しても入らない形は、そのフレームでは描かない。
- 空にした atlas には、波線の形だけが入っている。波線の形を描かないときは、何も入っていない。
- 空の atlas に入る形でも、波線の形の右にも下にも入らなければ、空にした atlas には入らない。
- 空にした atlas にも入らない形は描かない。このとき、atlas は一杯になったとは扱わない。空にしても入らないので、フレームを作り直しても描けないからである。
- インクのない文字と、空にした atlas にも入らない形は、描かないものとしてキーと一緒に覚える。次に atlas を空にするまで、ラスタライズし直さない。
- 覚えているキーが 65536 個以上あるときは、描かないとわかった新しいキーを覚えない。インクのない文字は atlas を使わないので、atlas が一杯にならないまま、キーだけが増え続けることがあるからである。
- このときは、atlas が一杯になったときと同じ手順を踏む。数の根拠は [D31](decisions.md#d31-キーが-65536-個以上あれば描かない新しいキーは覚えない) にある。
- 形を atlas に入れたキーは、キーが 65536 個以上あっても覚えて描く。このキーの数は、atlas の広さで限られるからである。
- 作り直すフレームには、preedit のインスタンスも含む。
- preedit の文字で atlas が一杯になったときは、atlas を空にしない。新しい空の atlas に、`Ui` からフレームを作り直す。
- atlas を空にしないのは、preedit のために grid の形が欠けないようにするためである (R4.3)。空にした atlas には、grid の形を行の順に詰め直す。詰める順が変わると、前の atlas に入っていた形が入らないことがある。
- 新しい atlas が一杯にならなければ、新しい atlas と作り直したフレームを使う。一杯になれば、新しい atlas を捨てる。
- preedit だけを描き直すときは、`Ui` が最後の `flush` の時点の状態で、[描く flush](#描く-flush-r47) の条件を満たすときに限り、フレームを作り直す。通知の途中の `Ui` からはフレームを作らないからである (R2.2)。
- preedit を描く前から atlas が一杯なら、フレームを作り直さない。
- フレームを作り直さないときと、新しい atlas を捨てたときは、入らなかった preedit の文字を描かずに描く。一杯の atlas は、次に描く `flush` で、一杯になったときと同じ手順で空にする。
- フォントが変わったとき (R5.3) と、表示倍率が変わったとき (R5.6) は、atlas を作り直す。

### ビューとレイヤー (R4.6, R4.7, R5.6)

- ウィンドウの内容のビューは、CAMetalLayer を backing layer に持つ NSView のサブクラスである。キー入力と IME も、このビューで受ける。
- フレームの大きさは、ビューの大きさに表示倍率を掛けたピクセル数である。
- ビューの大きさが変わってから次のフレームを描くまで、前のフレームは引き伸ばさずに左上に置く。前のフレームが覆わない部分は、レイヤーの背景色で見える。
- レイヤーの背景色は、既定の背景色にする (R4.6)。
- 色は sRGB として表示する。
- フレームは、Core Animation の transaction と一緒に表示する。
- フレームを `present` したら、すぐにその transaction を commit する。1 つの transaction で drawable を 2 つ `present` すると、後の drawable は次の `present` まで表示されないからである ([D19](decisions.md#d19-present-のたびに-core-animation-の-transaction-を-commit-する))。
- 最初のフレームは、ウィンドウを表示する前に commit する。そのため、空のウィンドウは見えない。
- 表示倍率が変わったら、atlas を作り直し、grid の大きさを計算し直す。大きさが変われば `TryResize` を送る。ポイントで見たセルの大きさが、表示倍率で変わることがあるからである ([レイアウト](#レイアウト-r61))。
- その後、`Ui` が最後の `flush` の時点の状態で、[描く flush](#描く-flush-r47) の条件を満たしていれば、すぐに描き直す。そうでなければ、次に描く `flush` で描き直す。`TryResize` を送ったときは、nvim が新しい大きさを伝えるまで、条件を満たさない。

## 見た目

### guifont の書式 (R5.1)

`guifont` はフォントの一覧である。GUI は先頭から順に読み込みを試し、最初に読み込めたフォントを使う。

- 要素はカンマで区切る。`\,` はカンマそのものを表す。カンマの後の空白は無視する。
- 各要素は `名前:オプション:オプション…` の形をとる。
- `hN` は高さ、`wN` はセルの幅である。単位はどちらもポイントで、小数も使える。
- `wN` は、表示倍率を掛けて整数のピクセル数に丸めてから、セルの幅に使う ([セルの位置](#セルの位置))。
- `N` は 1 以上 500 以下でなければならない。範囲の外の値と、数として読めない値のオプションは無視する。`inf` と `nan` も無視する。
- 上限の 500 は atlas の大きさから決めた。atlas の一辺は 2048 ピクセルで、表示倍率は 2 まである。高さが 500 以下なら、縦と横が高さの 2 倍までの文字の形は空の atlas に入る。幅が 500 以下なら、1 セル分の波線の形も atlas に入る。
- 下限の 1 ポイントは、表示倍率 1 の 1 ピクセルである。高さが 1 より小さい文字は、表示倍率 2 でも 2 ピクセルに満たない。幅が 1 以上なら、セルの幅は四捨五入しても 1 ピクセル以上になる ([セルの位置](#セルの位置))。
- ほかのオプションは無視する。エラーにはしない。
- 空の要素と `*` は飛ばす。
- 高さがなければ 12 ポイントを使う。幅がなければ、フォントの `0` の送り幅を使う。
- 要素の名前は、CoreText の `kCTFontNameAttribute` に入れた記述子を `CTFontDescriptorCreateMatchingFontDescriptor` で照合する。ファミリー名と PostScript 名のどちらでも一致する。一致するフォントがなければ、その要素は読み込めなかったとする。
- `CTFontCreateWithName` は、一致しない名前にも Helvetica を返す。そのため、照合には使わない ([D14](decisions.md#d14-guifont-の名前は-kctfontnameattribute-で照合する))。
- どの要素も読み込めなければ、システムの等幅フォント `NSFont.monospacedSystemFont` を使う。高さと幅は、先頭の要素のものを使う。太さは regular にする。

起動時のフォントは、nvim 0.12.6 の `guifont` の既定値 `SF Mono,Menlo,Monaco,Courier New,monospace` を、`linespace` を 0 として解釈したものである。GUI は attach の前に nvim の `guifont` を知らないので、この値で最初の `cols` と `rows` を計算する。設定で `guifont` を変えていれば、最初の `flush` で grid の大きさを計算し直す。手順は [起動の順序](#起動の順序-r11-r12-r18-r19-r47) の 4 にある。

例を示す。

| `guifont` | 解釈 |
|---|---|
| `PlemolJP Console NF Medium:h12` | 名前 `PlemolJP Console NF Medium`、高さ 12 |
| `SF Mono,Menlo,Monaco,Courier New,monospace` | 5 つの名前。高さと幅はなし |
| `Foo\,Bar:h11.5:w7` | 名前 `Foo,Bar`、高さ 11.5、幅 7 |
| `Menlo:h0:w2100` | 名前 `Menlo`。高さと幅は範囲の外なので、なし |

### linespace (R5.2)

`linespace` は行の高さに足すポイント数である。負の値も使える。

- 足した後のセルの高さが 1 ポイントより低くなるなら、`linespace` を 0 として扱う。そのような高さは、表示倍率 1 で 1 ピクセルに満たない。0 以下の高さでは、行が重なるか、上下が逆になる。

### レイアウト (R6.1)

セルの大きさとウィンドウの内側の大きさから grid の大きさを計算する。単位はピクセルである。ウィンドウの内側の四辺に、6 ポイントの余白を付ける。

```
padding = round(6 × scale)
cols = max(1, floor((window_width × scale - 2 × padding) / cell_width))
rows = max(1, floor((window_height × scale - 2 × padding) / cell_height))
```

- `scale` は表示倍率である。`window_width` と `window_height` は、ウィンドウの内側の大きさで、単位はポイントである。
- `cell_width` と `cell_height` は、[セルの位置](#セルの位置) で丸めたピクセル数である。
- 余白は、macOS のウィンドウの角の丸みで、四隅のセルが欠けないようにするためのものである ([D18](decisions.md#d18-ウィンドウの四辺に-6-ポイントの余白を付ける))。
- 余白の値は GUI が固定で持つ。nvim に対応するオプションがないので、設定にはしない。
- `font::grid_size` の `window` には、ウィンドウの内側から余白を除いたピクセル数を渡す。`cell` には `cell_width` と `cell_height` を渡す。
- ポイントで見たセルの大きさは、表示倍率で変わることがある。たとえば、PlemolJP Console NF Medium 12 pt の送り幅 6.336 pt は、表示倍率 1 で 6 ピクセル、表示倍率 2 で 13 ピクセルになる。ポイントで見ると、6 pt と 6.5 pt である。そのため、表示倍率が変わると、同じ大きさのウィンドウでも `cols` と `rows` が変わることがある (R5.6)。
- grid で埋まらない端の部分は、右と下に残る。余白とこの部分は、既定の背景色で塗る (R4.6)。

### nvim が変えた大きさを戻す (R6.5)

`:set columns`、`:set lines`、modeline の `columns` と `lines` で、nvim は grid の大きさを自分で変える。GUI はその大きさを使わない。最後に送った大きさの `TryResize` を送り直す。最後に送った大きさは、ウィンドウとフォントから計算した大きさである ([D30](decisions.md#d30-nvim-が自分で変えた大きさはウィンドウの大きさで戻す))。

`flush` を受け取ったとき、次の 4 つがすべて成り立てば、GUI は `TryResize` を送り直す。

- 最後に送った大きさの要求の返事が、すでに届いている。
- `Ui::size` が、前の `flush` のときと違う。最初の `flush` には前の `flush` がないので、違うとみなす。
- `Ui::size` が、最後に送った大きさと違う。
- 送り直した回数が 2 回より少ない。回数は、起動の `UiAttach`、ウィンドウとフォントから計算した大きさが変わったときの `TryResize`、`Input`、`SetFocus(true)` を送るたびに 0 に戻す。

GUI は、送り直すかどうかを、その `flush` を描くかどうかより先に決める。手元に後の `flush` があって描かない `flush` でも、送り直すかどうかを決める ([スレッド](#スレッド-r25-r26))。送り直した後は、大きさが一致せず、返事も届いていないので、[描く flush](#描く-flush-r47) の規則でその `flush` を描かない。nvim が送り直した大きさに戻すまで、nvim が変えた大きさの grid は描かない。

- `TryResize` で送った大きさを nvim が受け付けなかったときは、送り直さない。nvim は受け付けなかった大きさを返事より前の `flush` で伝えるので、返事の後の `flush` では大きさが変わっていない ([D15](decisions.md#d15-nvim-が決めた大きさでも描く))。
- `UiAttach` の返事は、`grid_resize` より先に届く。attach で送った大きさを nvim が受け付けなかったときは、最初の `flush` で 1 回だけ送り直す。
- modeline のあるファイルを起動時に開くと、nvim は最初の `flush` で modeline の大きさを伝える。このときも送り直す。
- `VimResized` の autocmd が `vim.schedule` などで後から `columns` か `lines` を変えると、nvim は送り直した大きさをすぐに打ち消す。この送り合いは、`Input` なしで続く。GUI は 2 回送り直したら送らなくなるので、送り合いは止まる。grid は nvim が変えた大きさのまま残る。
- 人が打ったコマンドで nvim が大きさを変えたときは、何回目でも送り直す。コマンドのキーを `Input` で送ったときに、回数が 0 に戻るからである。modeline のあるファイルで `:e!` を何回打っても、grid はそのたびにウィンドウの大きさに戻る。
- ほかのツールが modeline のあるファイルを書き換えると、ウィンドウがフォーカスを得たときに、nvim がファイルを読み直して大きさを変えることがある。GUI は、この大きさも何回目でも送り直す。`SetFocus(true)` を送ったときに、回数が 0 に戻るからである ([D30](decisions.md#フォーカスで数え直す))。
- 上の autocmd を入れたまま、人が大きさを変えるコマンドを打つと、GUI はまた 2 回送り直してから止まる。
- `Input` もウィンドウの大きさの変化もフォーカスの変化もないまま、nvim が大きさを 3 回変えると、3 回目の大きさは戻さない。たとえば、modeline のあるファイルを起動時に開き、timer で `:e!` を 2 回実行すると、2 回目の `:e!` の大きさは残る。GUI は、この変化と上の autocmd を、送り直した回数でしか見分けられない ([D30](decisions.md#送り直す回数))。
- ウィンドウかフォントで大きさが変わると、GUI は新しい大きさを送る。その後は、また 2 回まで送り直す。

## ウィンドウとアプリ (R5.5, R6)

- bundle ID は `io.github.gitusp.neovim-gui` とする。GitHub の `gitusp` から作った逆 DNS の名前である。Karabiner-Elements と macSKK はこの ID でアプリを見分ける。
- `NSUserDefaults` の値は bundle ID ごとに保存される。bundle ID を変えると、保存したウィンドウのフレームは使われなくなる。
- アプリは、Dock に出る通常のアプリとして動く。最初のフレームでウィンドウを表示するときに、アプリを前面に出す。
- タイトルバーは透明にし、内容をウィンドウ全体に広げる。信号機のボタンは表示しない。タイトルの文字列も表示しない。`set_title` の値は、表示しなくても NSWindow のタイトルに入れる (R6.3)。
- ウィンドウのフレームは `setFrameAutosaveName` で保存する。保存名は `main` である。
- 保存されたフレームがなければ、ウィンドウの内側を、[起動時のフォント](#guifont-の書式-r51) の 80 列 24 行に[四辺の余白](#レイアウト-r61)を足した大きさにし、画面の中央に置く。セルの大きさは、ウィンドウの表示倍率で決める。
- GUI は起動引数を受け付けない。起動引数があれば、GUI は [起動できないとき](#起動できないとき-r19) の扱いで終わる。GUI の起動引数は nvim に渡さない (R1.3)。ファイルは、nvim の中で開くか、Finder や Dock から開く ([ファイルを開く](#ファイルを開く-r8))。テストが使う `run_inactive` は、保存名を空にし、受け取った引数をすべて nvim に渡す。
- メニューは作らない。Cmd 付きのキーは `performKeyEquivalent` で受け取り、生のキーとして送る。
- ウィンドウを閉じる操作 (`performClose:` など) では、`confirm qa` を実行し、閉じる操作を取り消す (R6.4)。
- アプリの終了の要求 (Dock の「終了」など) でも、`confirm qa` を実行し、終了を取り消す。終了を取り消さないと、nvim の保存していない変更が失われる。
- GUI が終わるのは、nvim が終了したときだけである (R1.4)。nvim が終了した後の終了の要求は、そのまま受け入れる。
- ウィンドウが key になったら `SetFocus(true)` を、key でなくなったら `SetFocus(false)` を送る (R6.2)。`SetFocus(true)` は、[nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65) で送り直す回数も 0 に戻す。
- 起動時に、`ApplePressAndHoldEnabled = NO` を `NSUserDefaults` の `registerDefaults` でアプリの既定値として登録する (R1.6)。

### .app (R1.5)

`.app` は `tools/bundle.py` で作る。`golden.py` と同じく、Python の標準ライブラリだけを使う。

```sh
python3 tools/bundle.py
```

- `cargo build --release -p neovim-gui --message-format=json-render-diagnostics` を実行する。ビルドが失敗したら、`.app` に触れずに終了コード 1 で終わる。
- 包む実行ファイルのパスは、cargo が標準出力に書く `compiler-artifact` の `executable` から読む。`target/release` を決め打ちすると、`CARGO_TARGET_DIR` や `build.target` で出力先が変わったときに、古い実行ファイルを包んでしまう。
- `.app` は、実行ファイルと同じディレクトリに `neovim-gui.app` として作る。既定の出力先では `target/release/neovim-gui.app` になる。
- `build.target` に複数のターゲットを書くと、cargo はターゲットごとに実行ファイルを作る。`.app` も、それぞれの実行ファイルの隣に 1 つずつ作る。
- 実行ファイルは `neovim-gui.app/Contents/MacOS/neovim-gui` に写す。
- `.app` を 1 つ作り終えるごとに、そのパスを 1 行で標準出力に書く。
- `Contents/Info.plist` の `CFBundleIdentifier` は `io.github.gitusp.neovim-gui`、`CFBundleExecutable` は `neovim-gui`、`CFBundlePackageType` は `APPL` である。`NSHighResolutionCapable` は true にする。
- `assets/icon/AppIcon.icns` を `Contents/Resources/AppIcon.icns` に写し、`CFBundleIconFile` を `AppIcon` にする。
- `NSHumanReadableCopyright` は `App icon based on the Neovim logo by Jason Long, CC BY 3.0 (https://creativecommons.org/licenses/by/3.0/).` にする。Finder の「情報を見る」に出る。
- `CFBundleDocumentTypes` は、要素を 1 つだけ持つ配列にする。要素の `CFBundleTypeName` は `File`、`CFBundleTypeRole` は `Editor`、`LSHandlerRank` は `Alternate`、`LSItemContentTypes` は `["public.data"]` である ([ファイルを開く](#ファイルを開く-r8))。
- ファイルをすべて置いた後で、`codesign --force --sign - neovim-gui.app` で `.app` 全体に ad hoc で署名する。署名した後は、`.app` の中のファイルを変えない。
- リンカも実行ファイルに ad hoc で署名する。その署名は `Info.plist` とアイコンを覆わない。identifier も bundle ID ではなく、`neovim_gui-` にハッシュを付けたものになる。そのままの `.app` は `codesign --verify --strict` に失敗する。
- `.app` 全体に署名すると、`Info.plist` と `Contents/Resources` が署名に入る。identifier は bundle ID の `io.github.gitusp.neovim-gui` になる。macOS は、TCC の許可などで、署名を使ってアプリを見分ける。
- Developer ID ではなく ad hoc で署名するのは、証明書を持たない人も、手元で作って使えるようにするためである。
- `.app` を `/Applications` などに置くのは、使う人が行う。`bundle.py` は cargo の出力先の外に書かない。

### アイコン (R1.7)

アイコンは Neovim のロゴから作る。ロゴは Jason Long の作品で、CC BY 3.0 で使える ([D26](decisions.md#d26-アイコンは-neovim-のロゴを-cc-by-30-の表示つきで使う))。

- `assets/icon/neovim-mark.svg` は、neovim.io の `static/logos/neovim-mark.svg` を変えずに写したものである。
- `assets/icon/README.md` に、作者、ライセンス、元のファイル、手を加えた内容を書く。このディレクトリのファイルは、リポジトリの MIT と Apache-2.0 ではなく、CC BY 3.0 で使う。
- `assets/icon/AppIcon.icns` は `swift tools/icon.swift` で作り、リポジトリに入れる。`bundle.py` は写すだけにして、Python の標準ライブラリだけで動くようにする。
- 図は 1024 ポイント四方を基準にする。中央の 824 ポイント四方の角丸の正方形を白で塗る。角の半径は 185.4 ポイントである。角丸の正方形の下に、黒 30% の影を、下へ 10 ポイント、ぼかし 20 ポイントで付ける。
- マークは、高さを 600 ポイントにして中央に描く。幅は SVG の縦横の比で決まる。
- 16、32、128、256、512 ピクセルと、それぞれの 2 倍の画像を SVG から直接描き、`iconutil` で `.icns` にまとめる。SVG は AppKit の `NSImage` が描く。
- 図を変えたら、`AppIcon.icns` を作り直し、同じコミットに入れる。

## ファイルを開く (R8)

Finder の「このアプリケーションで開く」、Finder でのダブルクリック、Dock のアイコンへのドロップは、どれも Apple Event で GUI に届く。AppKit は、delegate の `application:openURLs:` を呼ぶ。GUI はファイルを開かない。GUI はパスを nvim の User autocmd に渡し、開き方は init.lua が決める ([D42](decisions.md#d42-finder-と-dock-から開くファイルは-user-autocmd-で-nvim-に渡す))。

- `.app` は、`public.data` のファイルを開けると宣言する ([.app](#app-r15))。`.rs`、`.lua`、`.vim`、`.gitignore` などのテキストのファイルは、`public.text` に含まれず、`public.data` にだけ含まれるからである。そのため、画像や PDF の「このアプリケーションで開く」にも GUI が出る。
- `LSHandlerRank` は `Alternate` にする。GUI は、ほかのアプリから既定を奪わない。GUI を既定にするかどうかは、使う人が Finder の「情報を見る」で決める。
- ディレクトリは宣言しない。ディレクトリは `public.folder` で、`public.data` に含まれない。
- `application:openURLs:` は、届いた URL のうちファイルの URL から、`path` を届いた順に集める。ファイルの URL でないものは捨てる。集めたパスが 1 つ以上あれば、`Open(paths)` を 1 回送る。1 回の呼び出しで届いた複数のファイルは、1 つの `Open` になる。
- GUI は `Open` の返事を使わない。
- `Open` は、`crates/core/src/open.lua` を `nvim_exec_lua` で実行する。Lua は、パスを引数の文字列の配列として受け取る。パスは msgpack の文字列のまま届くので、shell にも Vim のコマンド行にも入らない ([D39](decisions.md#d39-fish-でも引数を変えずに渡す))。
- `open.lua` は、`nvim_exec_autocmds("User", {pattern = "NeovimGuiOpen", data = {paths = paths}})` を実行する (R8.2)。`vim.v.vim_did_enter` が 1 なら、すぐに実行する。0 なら、`once` の `VimEnter` の autocmd を作り、その中で実行する。nvim は、attach の後に届いた要求を、init.lua が autocmd を定義する前に実行することがある。`VimEnter` は、init.lua と `-c` の後に来る ([D42](decisions.md#initlua-より先に届く要求))。
- GUI の責務は、イベントを起こすところまでである。`NeovimGuiOpen` の autocmd がなければ、何も起こらない。`nvim_exec_autocmds` は、合う autocmd がなくても、エラーもメッセージも出さない (R8.4、[D42](decisions.md#autocmd-がないとき))。
- autocmd の中で `:edit` や `:tabedit` を使うときは、autocmd に `nested = true` を付ける。Vim の autocmd は、`nested` がなければ、中のコマンドが起こすイベントを起こさない。そのため、開いたバッファで `BufRead` と `FileType` が起こらず、`filetype` が空のままになる ([D42](decisions.md#nested-がない-autocmd))。
- 新しいタブで開く init.lua の例を示す。`fnameescape` は、`%`、`#`、`|`、空白を含むファイル名を、名前のまま開くために使う。

```lua
vim.api.nvim_create_autocmd("User", {
	pattern = "NeovimGuiOpen",
	nested = true,
	callback = function(ev)
		for _, path in ipairs(ev.data.paths) do
			vim.cmd("tabedit " .. vim.fn.fnameescape(path))
		end
	end,
})
```

- `open -n` で GUI を 2 つ起動しているとき、どちらに Apple Event が届くかは macOS が決める。GUI は、ほかの GUI と調整しない。届いた GUI が、自分の nvim に渡す ([D42](decisions.md#apple-event-の届き方))。
- ウィンドウへのドロップは扱わない。ドロップは、ビューがドラッグの受け先になる別の仕組みで届く。[philosophy.md](philosophy.md#やらないこと) は、マウス操作を作らないと決めている。

## core の公開 API

ゴールデンテストはこの API だけを使う。実装はこの形を守る。

```rust
pub mod rpc {
	pub enum Value {
		Nil,
		Bool(bool),
		Int(i64),
		Float(f64),
		Str(String),
		Bin(Vec<u8>),
		Array(Vec<Value>),
		Map(Vec<(Value, Value)>),
		Ext(i8, Vec<u8>),
	}
	pub enum Message {
		Request { id: u32, method: String, params: Vec<Value> },
		Response { id: u32, error: Value, result: Value },
		Notification { method: String, params: Vec<Value> },
	}
	pub struct Decoder;
	impl Decoder {
		pub fn new() -> Decoder;
		pub fn push(&mut self, bytes: &[u8]);
	}
	impl Iterator for Decoder {
		type Item = Message;
	}
	pub enum Request {
		SetClientInfo,
		UiAttach { cols: u16, rows: u16 },
		GetApiInfo,
		InstallCmdtypeHook { channel: i64 },
		TryResize { cols: u16, rows: u16 },
		Input(String),
		Command(String),
		SetFocus(bool),
		Open(Vec<String>),
	}
	pub fn encode(id: u32, request: &Request) -> Vec<u8>;
	pub fn encode_error(id: u32, message: &str) -> Vec<u8>;
}

pub mod ui {
	pub struct Ui;
	pub enum CursorShape {
		Block,
		Horizontal(u8),
		Vertical(u8),
	}
	pub struct HlAttr {
		pub foreground: Option<u32>,
		pub background: Option<u32>,
		pub special: Option<u32>,
		pub bold: bool,
		pub italic: bool,
		pub underline: bool,
		pub undercurl: bool,
		pub strikethrough: bool,
		pub reverse: bool,
		pub dim: bool,
		pub conceal: bool,
		pub overline: bool,
		pub blend: u8,
	}
	pub fn flushes(msg: &rpc::Message) -> bool;
	impl Ui {
		pub fn new() -> Ui;
		pub fn handle(&mut self, msg: &rpc::Message) -> bool;
		pub fn size(&self) -> (u16, u16);
		pub fn cell(&self, row: u16, col: u16) -> &str;
		pub fn hl(&self, row: u16, col: u16) -> &HlAttr;
		pub fn default_colors(&self) -> (u32, u32, u32);
		pub fn cursor(&self) -> (u16, u16);
		pub fn mode(&self) -> &str;
		pub fn cmdtype(&self) -> &str;
		pub fn guifont(&self) -> &str;
		pub fn linespace(&self) -> i64;
		pub fn title(&self) -> &str;
		pub fn cursor_shape(&self) -> CursorShape;
		pub fn cursor_hl(&self) -> Option<&HlAttr>;
		pub fn busy(&self) -> bool;
	}
}

pub mod keys {
	pub struct Mods { pub shift: bool, pub ctrl: bool, pub alt: bool, pub cmd: bool }
	pub struct KeyEvent { pub keycode: u16, pub chars: String, pub chars_ignoring_mods: String, pub mods: Mods }
	pub fn encode(ev: &KeyEvent) -> Option<String>;
	pub fn escape_text(s: &str) -> String;
}

pub mod input {
	pub enum Route { Ime, Raw }
	pub enum Effect {
		Send(String),
		Preedit { text: String, cursor_utf16: usize },
		ClearPreedit,
		ClearPreeditAtFlush,
		DiscardMarkedText,
	}
	pub enum KeyDown { Done(Vec<Effect>), AskIme }
	pub fn route(mode: &str, cmdtype: &str, mods: &Mods) -> Route;
	pub struct Input;
	impl Input {
		pub fn new() -> Input;
		pub fn set_mode(&mut self, mode: &str) -> Vec<Effect>;
		pub fn set_cmdtype(&mut self, cmdtype: &str) -> Vec<Effect>;
		pub fn key_down(&mut self, ev: &KeyEvent) -> KeyDown;
		pub fn insert_text(&mut self, s: &str) -> Vec<Effect>;
		pub fn set_marked_text(
			&mut self,
			s: &str,
			selected_location_utf16: usize,
			selected_length_utf16: usize,
		) -> Vec<Effect>;
		pub fn unmark_text(&mut self) -> Vec<Effect>;
		pub fn do_command(&mut self);
		pub fn finish_ime(&mut self, ev: &KeyEvent) -> Vec<Effect>;
	}
}

pub mod font {
	pub struct FontSpec { pub name: String, pub height: Option<f64>, pub width: Option<f64> }
	pub fn parse_guifont(s: &str) -> Vec<FontSpec>;
	pub fn grid_size(window: (f64, f64), cell: (f64, f64)) -> (u16, u16);
}
```

- `Decoder` は、`push` されたバイトでメッセージが完成するたびに、それを返す。`next` が `None` を返しても、次の `push` の後はまたメッセージを返す。
- `Value::Str` は、UTF-8 として読めないバイトを U+FFFD に置き換える。
- `Value::Int` は、i64 に収まる整数だけを持つ。i64 に収まらない uint64 は、`Nil` として読む。nvim の API の Integer は符号つきの 64 ビットなので、nvim はこの値を送らない。
- `rpc::encode_error` は、msgid が `id` の要求へのエラーの返事 `[1, id, message, nil]` を作る。
- `Ui::handle` は、redraw と `neovim_gui_cmdtype` の通知だけを扱い、ほかのメッセージは無視する。
- `Ui::handle` は、`flush` を含む redraw の通知を適用したときに true を返し、それ以外では false を返す。nvim は `flush` を通知の最後に置くので、true が返ったときの状態は `flush` の時点の状態である ([D13](decisions.md#d13-flush-は-redraw-の通知の最後に来る))。
- `ui::flushes` は、`Ui::handle` が同じメッセージに返す値を、状態を変えずに返す。main は、これで手元の最後の `flush` を探す ([スレッド](#スレッド-r25-r26))。
- `Ui::size` は `(cols, rows)` を返す。
- `Ui::cell` は、全角文字の右半分に空文字列を返す。
- `Ui::hl` は、そのセルの `hl_attr_define` の内容を返す。色が指定されていなければ `None` になる。
- `HlAttr` の真偽値は、`rgb_attr` にキーがなければ false である。`blend` は、キーがなければ 0 である。nvim は `blend` を 0 から 100 の整数で送る。
- `underdouble`、`underdotted`、`underdashed` は、`underline` として読む。nvim の TUI も、下線の種類を受け付けない terminal では、普通の下線で描かせる ([D43](decisions.md#下線の種類))。
- `standout` は、`reverse` として読む。nvim の TUI が使う Ghostty と xterm の terminfo は、`standout` を `reverse` と同じ SGR 7 にする ([D43](decisions.md#standout))。
- `Ui::cursor` と `Ui::cell` の行と列は 0 から数える。
- `Input::new` のモードは `normal`、cmdline の種類は空文字列である。
- `Ui::cmdtype` は、最後に届いた `neovim_gui_cmdtype` の値を返す。まだ届いていなければ空文字列を返す。
- `Ui::cursor_shape` は、`mode_idx` で `mode_info` を引いた要素の形を返す。`mode_info_set` がまだ届いていないとき、`cursor_style_enabled` が false のとき、`mode_idx` が表の外のときは `Block` を返す。
- `Ui::cursor_hl` は、カーソルの `attr_id` の hl の内容を返す。`attr_id` が 0 のときと、`Ui::cursor_shape` が上の理由で `Block` を返すときは `None` を返す。
- `Ui::busy` は、`busy_start` の後は true、`busy_stop` の後は false を返す。初めは false である。
- `Input::key_down` は、経路が生なら `Done` に送る文字列を入れて返す。経路が IME なら `AskIme` を返す。preedit がないときの `<Esc>` は、ルート表で IME でも生として扱う (R3.14)。呼び出し側は `interpretKeyEvents` を呼び、届いた callback を `insert_text` などに渡し、最後に `finish_ime` を呼ぶ。
- `Input::do_command` は selector を受け取らない。どの selector でも、`finish_ime` が元のキーを生のキーとして送る (R3.7)。
- `Effect` の並びは、起きた順にする。preedit を消してから文字列を送る場合は、`ClearPreeditAtFlush` が `Send` より前に来る。`set_mode` と `set_cmdtype` で preedit を破棄する場合は、`DiscardMarkedText` が `ClearPreeditAtFlush` より前に来る。経路が IME のまま変わる場合は、preedit を残す。
- `set_mode` と `set_cmdtype` が返す効果は、`DiscardMarkedText` と `ClearPreeditAtFlush` だけである。どちらも描き直さないので、main がブロックの中で描くのは、手元の最後の `flush` のときだけになる ([D36](decisions.md#d36-経路の変化で破棄した-preedit-は次の-flush-まで描く))。
