# 仕様

この文書は GUI の構成、データの形、規則を定める。各節の見出しの横にある ID は [requirements.md](requirements.md) の要件を指す。

## 全体構成

GUI は 2 つの crate からなる。

- `crates/core` は AppKit と Metal に依存しない純粋なロジックを持つ。nvim との msgpack-rpc の変換、redraw の適用、キーの変換、IME の扱い、`guifont` の解釈、レイアウトの計算、拡大の並びの計算、画像の通知とセルの文字列の読み取り、マウスの位置とホイールの量の計算がここにある。ゴールデンテストはこの crate の公開 API だけを使う。
- `crates/app` は AppKit、Metal、CoreText、プロセス起動を持つ。core の結果を画面、キーボード、マウスにつなぐ。今あるのは、nvim の起動と接続、ウィンドウ、フォントの読み込み、描画、キー入力と IME、マウス、ファイルを開く Apple Event とドロップである。

release ビルドは、ルートの `Cargo.toml` の `lto = true` で作る。`crates/app` は、フレームを作るときに、セルごとに `crates/core` の関数を呼ぶ。LTO がなければ、その呼び出しは展開されない ([D48](decisions.md#d48-release-ビルドは-lto-で作る))。

### スレッド (R2.5, R2.6)

| スレッド | 仕事 | 書き換える状態 |
|---|---|---|
| main | AppKit のイベント、`Ui` と `Input` の更新、描画 | `Ui`, `Input`, 描画の資源 |
| reader | nvim の stdout を読み、バイト列を main に渡す。nvim のプロセスが終わったら、main に知らせる | なし |
| writer | main が `rpc::encode` と `Ui::reply` で作ったバイト列を nvim の stdin に書く | なし |
| GPU | 起動時に Metal の device、command queue、pipeline を作り、main に渡して終わる | なし |
| 画像 | load の通知で受け取ったファイルを ImageIO で読み、テクスチャを作って main に渡す ([読み込み](#読み込み-r103-r104-r109-r1011)) | なし |

reader は読んだバイト列を加工せずに main へ渡す。main がまだ受け取っていないバイト列があれば、reader は新しいバイト列をその後ろに足し、main へのブロックを増やさない。main はブロックを扱うとき、それまでに届いたバイト列をすべて受け取る。

main は受け取ったバイト列を `rpc::Decoder` に渡す。`Decoder::messages` が返すメッセージを、1 つずつ次の順に扱う。扱ったメッセージは、`Decoder::release` で手放す。

1. `GetApiInfo` への返事なら、`InstallCmdtypeHook` を送る。
2. 最後に送った `UiAttach` か `TryResize` への返事なら、返事が届いたことを覚える ([描く flush](#描く-flush-r47))。
3. nvim からの要求なら、`Ui::reply` で返事をする ([メッセージの形](#メッセージの形-r23))。`image::notification` が値を返す通知なら、[読み込み](#読み込み-r103-r104-r109-r1011) の規則で扱う。それ以外のメッセージは `Ui::handle` に渡す。
4. `Ui::mode` と `Ui::cmdtype` を `Input::set_mode` と `Input::set_cmdtype` に渡し、返った効果を溜める。値が前と同じなら、どちらも効果を返さない。
5. `Ui::handle` が true を返したら、[nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65) の規則で、`TryResize` を送り直すかどうかを決める。描かない `flush` でも決める。
6. そのメッセージが、手元のメッセージのうち `ui::flushes` が true になる最後のものなら、[描く flush](#描く-flush-r47) の規則に従って描画する。手元に後の `flush` があれば、描かない。

手元の最後の `flush` では、main は手順 6 の前に、溜めた効果を起きた順に実行する。その `flush` より後のメッセージの効果は、それらをすべて扱った後に実行する。手元に `flush` がなければ、すべてのメッセージを扱った後に実行する。

main は `flush` のたびには描かない。nvim は、`jobwait()` で待つ間に 1 秒あたり約 870 回 `flush` を送る。1 回の描画は `nextDrawable` で待つので、すべての `flush` を描くと、main の遅れが溜まり続ける。その間、キーも画面も止まる ([D27](decisions.md#d27-手元の最後の-flush-だけを描く))。

画像のスレッドは、読み終えた画像を main のキューに送る。main は、受け取った画像を持ち、返事を送る ([読み込み](#読み込み-r103-r104-r109-r1011))。画像を受け取っても、描き直さない。その画像を指すセルは、プラグインが返事の後に置くので、次の `flush` で描く。

画像のスレッドは、[起動の順序](#起動の順序-r11-r12-r18-r19-r47) の手順 1 の直後に始まる。画像のスレッドは、load を届いた順に 1 つずつ扱う。前の画像を読み終えてから、次の画像を読む。

- 画像のスレッドは、最初の画像を読む前に、`MTLCreateSystemDefaultDevice` で Metal の device を得て、自分の command queue を作る。
- GPU スレッドも、同じ関数で device を得る。この関数は、同じプロセスの中では同じ device のオブジェクトを返す。そのため、画像のテクスチャは、描画と同じ device のものになる。単体テストが、これを確かめる。
- 画像のスレッドは、mip level を作るコマンドが終わるのを待ってから、テクスチャを main に渡す。渡した後は、そのテクスチャに触れない。
- 画像のスレッドは、1 つの load を autorelease pool の中で扱う。`thread::spawn` で作ったスレッドには pool がない。pool がないと、Metal と Foundation が autorelease したオブジェクトは解放されない ([D70](decisions.md#d70-画像のスレッドはload-ごとに-autorelease-pool-を空にする))。

状態を書き換えるのは main だけである。reader とバイト列を受け渡すところだけにロックを使う。

`Input` はメッセージの後の `Ui::mode` だけを見るので、1 つの通知に `mode_change` が 2 つ以上あると、途中のモードは `Input` に届かない。golden の記録には、そのような通知はなかった ([D13](decisions.md#d13-flush-は-redraw-の通知の最後に来る))。

GUI は、nvim のプロセスが終わったら終了する (R1.4)。nvim のプロセスとは、GUI が起動した shell のプロセスである。shell は nvim を `exec` するので、同じプロセスが nvim になる。GUI は stdout の終わりを待たない。login shell の設定が起こした背景のジョブは、nvim の stdout になる pipe を fd 4 として受け継ぐ。そのため、nvim が終わっても stdout が閉じないことがある ([D28](decisions.md#d28-gui-は-nvim-のプロセスが終わったら終わる))。

reader は kqueue で、stdout に読めるバイト列があることと、nvim のプロセスが終わったことを待つ。プロセスが終わったら、reader はその時点で pipe にあるバイト列を読んで main に渡し、それから終了を main に知らせる。reader が待ち始める前にプロセスが終わっていたときも、同じ順で扱う ([D28](decisions.md#待ち始める前に終わったプロセス))。stdout の終わりを先に読んだときは、プロセスが終わるのを待ってから知らせる。どちらの場合も、終了の知らせは 1 回だけ届き、その後に届くものはない。終了の知らせは、プロセスの終了状態を持つ。main は終了の知らせを受けたら、GUI を終了する。`GetApiInfo` の返事が届いていれば、GUI の終了コードは、nvim の終了コードに関係なく 0 である。返事が届く前に終わったときは、[起動できないとき](#起動できないとき-r19) の扱いで終わる。

### 起動の順序 (R1.1, R1.2, R1.8, R1.9, R4.7)

1. `$SHELL -lc 'exec nvim --embed <&3 >&4 3<&- 4>&-'` で nvim を起動する。GUI の起動引数は、このスクリプトに入れない (R1.3、[D40](decisions.md#d40-gui-の起動引数を-nvim-に渡さない))。テストが `run_inactive` に渡す引数だけは、`--embed` の後ろに入れる。各引数は `'` で囲み、引数の中の `'` は `'\''` と、`\` は `'\\'` と書く。単一引用符の中に `'` と `\` を残さないので、POSIX shell と fish は、引数を同じバイト列として読む。fish は、単一引用符の中でも `\\` と `\'` をエスケープとして読むからである ([D39](decisions.md#d39-fish-でも引数を変えずに渡す))。引数は UTF-8 でなくてもよい。GUI は引数のバイト列を変えずに渡す。`SHELL` が設定されていなければ、GUI は shell を推測せず、[起動できないとき](#起動できないとき-r19) の扱いで終わる。`SHELL` のパスの最後の要素が `csh` か `tcsh` なら、GUI は nvim を起動せず、同じ扱いで終わる。csh と tcsh は `-l` を `-c` と一緒に受け付けず、単一引用符の中の `!` と改行の扱いも POSIX shell と違うからである ([D29](decisions.md#d29-csh-と-tcsh-には対応しない))。GUI は、nvim の stdin と stdout にする pipe を 1 つずつ作る。shell は、stdin にする pipe を fd 3 で、stdout にする pipe を fd 4 で受け取る。`exec` の後ろのリダイレクトが、fd 3 と fd 4 を nvim の stdin と stdout に移し、nvim には fd 3 と fd 4 を残さない。shell 自身の stdin は `/dev/null` で、stdout は GUI の標準エラーである。そのため、login shell の設定が stdout に書いたバイト列は、GUI の標準エラーに出る。stdin を読む設定は、GUI の要求ではなく、stdin の終わりを読む ([D34](decisions.md#d34-nvim-との-pipe-は-shell-の-fd-3-と-fd-4-で渡す))。nvim と shell の標準エラーは、GUI の標準エラーをそのまま使う。nvim は GUI と同じ作業ディレクトリで起動する。ただし、GUI の作業ディレクトリが `/` なら、nvim は `HOME` のディレクトリで起動する (R1.8)。Dock、Finder、`open` は、アプリを `/` で起動するからである。`HOME` が設定されていなければ、`/` のままにする。GUI の作業ディレクトリが消えていて読めないときは、`/` と同じに扱う。
2. NSWindow を作り、保存されたフレームを読み込む。ウィンドウはまだ表示しない。[起動時のフォント](#guifont-の書式-r51)、ウィンドウの内側の大きさ、表示倍率から `cols` と `rows` を計算し、`SetClientInfo`、`UiAttach`、`GetApiInfo` を続けて送る。`SetClientInfo` には、このときのセルの大きさを入れる ([セルの大きさ](#セルの大きさ-r101-r102))。`SetClientInfo` を最初に送るのは、nvim が `nvim_ui_attach` を受け取るまでユーザーの設定を読まないからである。そのため、プラグインが GUI に要求を送る前に、チャンネルの種類が決まる ([メッセージの形](#メッセージの形-r23)、[D33](decisions.md#d33-gui-のチャンネルの種類は-msgpack-rpc-にする))。`GetApiInfo` の返事が届いたら、`result` の先頭の要素を自分のチャンネル番号とする。その番号で `InstallCmdtypeHook` を送り、[cmdline の種類のフック](#cmdline-の種類) を入れる。要求の中身は [nvim に送る要求](#nvim-に送る要求-r21) にある。
3. nvim の起動を待つ間に、GPU スレッドが Metal の device、command queue、pipeline を作る。shader は起動のたびにソースからコンパイルする。main は手順 1 の直後に GPU スレッドを起動し、最初のフレームを描くときに結果を受け取る。main は手順 2 の AppKit の準備で止まっているので、GPU の準備を main に足さない (R1.2, R7.1)。CAMetalLayer は、手順 2 でウィンドウの内容のビューと一緒に main で作る。
4. `Ui::handle` が true を返したとき、`Ui::guifont` か `Ui::linespace` が今のフォントを作った値と違えば、フォントを読み直し、grid の大きさを計算し直す。大きさが変われば `TryResize` を送る。セルの大きさのポイント数が変われば、その後に `SetClientInfo` を送り直す ([セルの大きさ](#セルの大きさ-r101-r102))。nvim は attach の後の最初の redraw の通知で `guifont` と `linespace` を送るので、最初の `flush` の時点では両方の値が分かっている ([D8](decisions.md#d8-見た目は-initlua-の-guifont-と-linespace-で決める))。起動の後に値が変わったときも、同じ手順で扱う (R5.3)。
5. 最初に [描く flush](#描く-flush-r47) で、最初のフレームを描き、ウィンドウを表示する。

パイプは、nvim が stdin を読み始めるまで要求を保つ。そのため、手順 2 の要求は nvim の起動を待たずに書ける。

### 起動できないとき (R1.9)

GUI は、nvim を動かせないと分かったら、理由を示してから終了コード 1 で終わる。Dock から起動した GUI の標準エラーは画面に出ないので、理由は標準エラーに書き、NSAlert でも示す。alert を閉じたら終わる。`run_inactive` で起動したときは、alert を出さずに標準エラーにだけ書く。テスト中にアプリを前面に出さないためである ([D17](decisions.md#d17-ctrl-と-cmd-のキーは-performkeyequivalent-で受ける))。

次のときに、この扱いで終わる。

- 起動引数がある。
- `SHELL` が設定されていない。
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
| `[0, msgid, method, params]` | `Request`、`Message::Request` | GUI が nvim に送る要求は `rpc::encode` で作る。nvim から届いた要求には、`neovim_gui_url` なら URL で、ほかはエラーで返事をする。 |
| `[1, msgid, error, result]` | `Message::Response` | 返事。`GetApiInfo`、`UiAttach`、`TryResize` の返事だけを使う。 |
| `[2, method, params]` | `Message::Notification` | 通知。redraw と `neovim_gui_cmdtype` を `Ui::handle` が扱う。`neovim_gui_image_load` と `neovim_gui_image_unload` は `image::notification` が読む。 |

- `rpc::Decoder` は、バイト列がどこで切れていても、メッセージを 1 つずつ返す。
- 上の 3 つの形にならない値は、`rpc::Decoder` が読み捨てる。
- `rpc::Decoder` は、メッセージを値の木にしない。メッセージの中の値は、届いたバイト列の上の `rpc::ValueRef` で、読むときに読む。木を作ると、メモリはバイト列の約 24 倍になり、main は nvim が書く速さに追いつかないことがある。理由は [D54](decisions.md#d54-メッセージは届いたバイト列の上で読む) にある。
- 値の終わりを探すときも、`ValueRef` が値を読み飛ばすときも、入れ子を再帰しない。そのため、どれだけ深い値が届いても、stack は溢れない ([D32](decisions.md#d32-msgpack-の配列と-map-は-64-段まで読む))。
- `neovim_gui_url` のほかの要求への返事は、`[1, msgid, "neovim-gui does not handle requests", nil]` である。msgid は要求のものを使う。`neovim_gui_url` への返事は、[リンク](#リンク-r119) にある。プラグインが `rpcrequest` で GUI のチャンネルに要求を送ると、nvim は返事が届くまで入力を処理しない。返事を受け取った `rpcrequest` は、この文字列を含むエラーになる。その後、nvim は入力の処理を続ける。
- nvim は、要求への返事を待つ間も、GUI から届いた要求を処理する。その処理の中でプラグインがまた `rpcrequest` を送ると、nvim が返事を待つ要求は 2 つになる。チャンネルの種類が `msgpack-rpc` でなければ、nvim は最後に送った要求への返事だけを受け付ける。ほかの返事が届くと、nvim はチャンネルを閉じて終了する。後に届いた要求から返事をしても、nvim が 2 つの返事を 1 回の読み取りで読めば、同じく終了する。nvim が内側の要求を待ち終えたかどうかは、GUI からは見えない。そこで GUI は、起動時に `SetClientInfo` で、チャンネルの種類を `msgpack-rpc` にする。この種類のチャンネルからは、nvim は待っているどの要求への返事も受け付ける。GUI は要求に、届いた順に返事をする。理由は [D33](decisions.md#d33-gui-のチャンネルの種類は-msgpack-rpc-にする) にある。
- msgid は、GUI が 1 から順に 1 ずつ増やす。`rpc::encode` は msgid を引数で受け取り、数えるのは呼び出し側である。
- `rpc::encode` は、各値を msgpack の最も短い形で書く。ただし、小数はいつも float 64 の形で書く。map のキーは、下の表に書いた順に並べる。`golden.py` の packer も同じ規則で書くので、同じ要求はバイト単位で一致する。

### nvim に送る要求 (R2.1)

GUI が送る要求は、次の 13 個だけである。`rpc::Request` の値ごとに、メソッドと引数が決まる。

| `Request` | メソッドと引数 | 送るとき |
|---|---|---|
| `SetClientInfo { cell_width, cell_height, commit }` | `nvim_set_client_info("neovim-gui", version, "msgpack-rpc", {}, {neovim_gui_scale = "2", neovim_gui_image = "1", neovim_gui_cell_width = w, neovim_gui_cell_height = h})`。`version` は、`commit` が `Some(c)` なら `{commit = c}`、`None` なら `{}`。`w` と `h` は、`cell_width` と `cell_height` を書いた文字列 | 起動。最初の要求。セルの大きさのポイント数が変わったとき ([セルの大きさ](#セルの大きさ-r101-r102)) |
| `UiAttach { cols, rows }` | `nvim_ui_attach(cols, rows, {ext_linegrid = true, ext_hlstate = true, rgb = true})` | 起動 |
| `GetApiInfo` | `nvim_get_api_info()` | 起動 |
| `InstallCmdtypeHook { channel }` | `nvim_exec_lua(code, [channel])`。`code` は `crates/core/src/cmdtype_hook.lua` の中身 | 起動。`GetApiInfo` の返事の後 |
| `TryResize { cols, rows }` | `nvim_ui_try_resize(cols, rows)` | ウィンドウとフォントから計算した大きさが変わったとき。nvim が grid の大きさを自分で変えたとき ([nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65)) |
| `Input(keys)` | `nvim_input(keys)` | `Input` が `Effect::Send` を返したとき |
| `Command(command)` | `nvim_command(command)` | 閉じる操作か終了の要求で `confirm qa` を実行するとき |
| `SetFocus(gained)` | `nvim_ui_set_focus(gained)` | ウィンドウが key になったとき (true) と、key でなくなったとき (false) |
| `Open(paths)` | `nvim_exec_lua(code, ["NeovimGuiOpen", paths])`。`code` は `crates/core/src/open.lua` の中身。`paths` は文字列の配列 | AppKit が `application:openURLs:` でファイルを渡したとき ([ファイルを開く](#ファイルを開く-r8)) |
| `Drop(paths)` | `nvim_exec_lua(code, ["NeovimGuiDrop", paths])`。`code` と `paths` は `Open` と同じ | ウィンドウへのドロップを受け付けたとき ([ドロップ](#ドロップ-r85r87)) |
| `Mouse { event, mods, row, col }` | `nvim_input_mouse(button, action, modifier, 0, row, col)`。`button`、`action`、`modifier` は [core の公開 API](#core-の公開-api) の規則で決まる。`ext_multigrid` を使わないので、grid は 0 である | [マウス](#マウス-r11) の規則で送るとき |
| `ImageLoaded { id, width, height }` | `nvim_exec_autocmds("User", {pattern = "NeovimGuiImage", data = {id = id, width = width, height = height}, modeline = false})` | 画像を読み終えたとき ([読み込み](#読み込み-r103-r104-r109-r1011)) |
| `ImageFailed { id, error }` | `nvim_exec_autocmds("User", {pattern = "NeovimGuiImage", data = {id = id, error = error}, modeline = false})` | 画像を読めなかったときと、load を受け付けなかったとき ([読み込み](#読み込み-r103-r104-r109-r1011)) |

GUI が起こす User autocmd には、`modeline = false` を渡す。渡さないと、nvim は合う autocmd の後に、現在のバッファの modeline を適用し直す。人や init.lua が変えたオプションが、modeline の値に戻る ([D61](decisions.md#d61-gui-が起こす-user-autocmd-はmodeline-を適用し直さない))。

GUI は、返事を待って止まることはない。`GetApiInfo` の返事が届いたら、`InstallCmdtypeHook` を送る。`UiAttach` と `TryResize` の返事は、[描く flush](#描く-flush-r47) を決めるのに使う。

### GUI のビルド (R1.10)

GUI は、自分を作ったコミットを、`nvim_set_client_info` の 2 つ目の引数 `version` で nvim に知らせる ([D64](decisions.md#d64-gui-のビルドはclient-info-の-version-で-nvim-に知らせる))。

- コミットを表す文字列は、`.app` を作るときに `tools/bundle.py` が決める ([.app](#app-r15-r110))。
- `crates/app` は、その文字列を、コンパイルのときに環境変数 `NEOVIM_GUI_COMMIT` から読む。読むのは `session.rs` の 1 か所だけである。
- `SetClientInfo` は、`version` を `{commit = id}` にする。`id` は、その文字列である。
- `cargo build` だけで作った GUI は、`NEOVIM_GUI_COMMIT` を持たない。この GUI は、`version` に `{}` を送る。
- nvim は、`version` に `major` がなければ、`major` を 0 にして持つ。そのため、`nvim_get_chan_info` が返す `version` は、`.app` の GUI では `{commit = id, major = 0}`、`cargo build` だけの GUI では `{major = 0}` になる。
- `NEOVIM_GUI_COMMIT` は、コンパイルのときにだけ使う。GUI は、コミットを環境変数に入れない。そのため、`:terminal` の shell、LSP のサーバー、ビルドのツールなど、nvim の子プロセスには、コミットが渡らない。
- nvim の中では、`nvim_list_uis()` の UI の `chan` を `nvim_get_chan_info` に渡し、返った `client.version.commit` を読む。
- `version` は、属性と同じ `SetClientInfo` で届く。そのため、属性と同じく、init.lua の中でも読める ([約束を知らせる](#約束を知らせる-r910))。

### 対応する redraw イベント (R2.4)

nvim は `[2, "redraw", [[name, args…], …]]` の形で通知を送る。1 つの name に複数の args が続くことがある。GUI は次のイベントを扱う。

| イベント | GUI の動作 |
|---|---|
| `grid_resize grid width height` | grid の大きさを変える。すべてのセルを空白と hl 0 にする。 |
| `grid_clear grid` | すべてのセルを空白と hl 0 にする。 |
| `grid_line grid row col_start cells wrap` | `cells` の各要素 `[text, hl_id?, repeat?]` を `col_start` から順に書く。`hl_id` がなければ、同じイベント内の直前のセルの値を使う。`repeat` がなければ 1。`wrap` は無視する。 |
| `grid_scroll grid top bot left right rows cols` | 範囲 `[top, bot) × [left, right)` の中身を `rows` 行だけ動かす。`rows > 0` なら上へ、`rows < 0` なら下へ動かす。空いたセルは変えない。nvim が後で `grid_line` を送る。 |
| `grid_cursor_goto grid row col` | カーソルを動かす。 |
| `default_colors_set rgb_fg rgb_bg rgb_sp cterm_fg cterm_bg` | 既定の色を変える。 |
| `hl_attr_define id rgb_attr cterm_attr info` | `rgb_attr` と、`info` から読んだ [倍率の印](#倍率の印-r91) と [画像の印](#画像の印-r105-r106) を hl の表に入れる。`rgb_attr` の `url` も、描かずに覚える ([リンク](#リンク-r119))。`cterm_attr` は無視する。 |
| `mode_info_set enabled mode_info` | カーソルの形の表を入れ替える。 |
| `mode_change mode mode_idx` | 現在のモードと `mode_idx` を変える。`Input` への伝え方は [スレッド](#スレッド-r25-r26) にある。 |
| `option_set name value` | `guifont`、`linespace`、`mousemoveevent` を覚える。ほかは無視する。 |
| `set_title title` | ウィンドウのタイトルを変える。 |
| `busy_start`, `busy_stop` | カーソルを隠す、表示する。 |
| `mouse_on`, `mouse_off` | マウスの操作を送るかどうかを覚える ([送るとき](#送るとき-r112))。 |
| `flush` | `Ui::handle` が true を返す。GUI は、手元の最後の `flush` を描く ([スレッド](#スレッド-r25-r26))。 |

grid の番号は `ext_multigrid` を使わないので常に 1 である。ほかのイベントは無視する。

`grid_resize` は、前の中身を残さない。nvim は、`grid_resize` の後、次の `flush` までに、すべてのセルを送り直すからである。nvim の TUI も、`grid_resize` で前の中身を捨てる (v0.13.0 の `src/nvim/tui/ugrid.c` の `ugrid_resize`)。

- 2026-12-12 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で確かめた。nvim は `golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、GUI と同じ要求で attach した。
- golden の 24 個のシナリオの記録と、80x24 で attach した nvim の出力を読んだ。この nvim には、`nvim_ui_try_resize`、`:set columns`、`:set lines`、`cmdheight`、タブ、分割で、大きさと配置を変えさせた。`grid_resize` は、合わせて 89 回届いた。どの回も、次の `flush` のときに、`grid_clear` も `grid_line` も書いていないセルはなかった。2 回測り、どちらも同じだった。
- more プロンプトの間に `nvim_ui_try_resize` を送ると、`grid_clear` は届かなかった。このときも、`grid_line` が、次の `flush` までにすべてのセルを書いた。40x10 から、50x12、30x8、40x11、60x10 に変えた。各 3 回測り、12 回とも同じだった。

`grid_line` と `grid_scroll` のうち、grid の外を指す部分は無視する。`grid_line` の行が grid の外なら、何も書かない。右の端を越えるセルは書かない。`grid_scroll` は、範囲のうち grid の中の部分だけを動かす。

全角文字の幅は、nvim が `grid_line` で右半分のセルを空文字列にして伝える。GUI はその幅で描くので (R4.2)、`ambiwidth` と `emoji` は覚えない。nvim 0.13.0 は、タイ語の音節 `สำ` と、濁点の付いた半角カナ `ｶﾞ` も、右半分を空文字列にした 2 セルで送る。nvim 0.12.7 は、どちらも 1 セルで送っていた。GUI は、ほかの全角文字と同じく 2 セル分の幅で描く ([D53](decisions.md#nvim-013-で-2-セルに戻った並び))。

redraw のほかに、GUI はフックが送る通知 `[2, "neovim_gui_cmdtype", [cmdtype]]` を扱う。`cmdtype` を覚える。プラグインが送る通知 `neovim_gui_image_load` と `neovim_gui_image_unload` も扱う ([読み込み](#読み込み-r103-r104-r109-r1011))。ほかの通知は無視する。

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
	mouse: bool,
	mousemoveevent: bool,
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
- `mouse` は、最後に届いたのが `mouse_on` なら true、`mouse_off` なら false である。どちらもまだ届いていなければ false である。nvim は、attach の直後の redraw で、どちらかを送る。
- `mousemoveevent` は、`option_set` で届いた `mousemoveevent` の値である。まだ届いていなければ false である。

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
- insert と terminal でも、カーソルが float に覆われている間、nvim は `replace` を送る。nvim は、覆われたカーソルを `replace` の形で描かせるために、モード名も替える。cmdline の間は替えない。
- nvim 0.13.0 では、カーソルのセルの一番上の float の `zindex` が、今のウィンドウの `zindex` より 50 以上大きいときに替える。float の `zindex` の既定は 50 で、float でないウィンドウは 0 として比べる。そのため、既定の float がカーソルに重なると替える。nvim 0.12.7 は、`zindex` に関係なく替える。
- nvim 0.13.0 の ui2 の cmdline のウィンドウも、`zindex` が 200 の float である。複数行のメッセージを出すと、このウィンドウは上に広がり、ウィンドウの最後の行のカーソルを覆う。insert のカーソルが画面の 1 行目にあると、メッセージの後の次のキーで、`replace` と `insert` が続けて届く。
- 最後に届いたモード名が `replace` の間、GUI はキーを生で送る。かなモードの IME でも、キーは変換されずに nvim に届く。preedit があれば、経路が生に変わったときに破棄する (R3.8)。float がカーソルから外れると、nvim は元のモード名を送り、経路も戻る。
- GUI はこの `replace` を直さない。本当の Replace モードとモード名も `mode_idx` も同じなので、GUI は見分けられない ([D66](decisions.md#d66-float-がカーソルを覆うときの-replace-も届いたモード名のとおりに扱う))。
- insert で `<C-o>` を押すと、モードは `normal` になり、1 つのコマンドの後で `insert` に戻る。その間のキーは生で送る。IME の状態は変わらない。
- `:` のコマンドラインは生のキーで打つので、IME がかなモードのままでも `:w` が打てる。`/`、`?`、`input()` は IME を通すので、日本語を入力できる。
- nvim 0.13.0 の Ex モード (`:exmode`、`1q:`) は cmdwin である。コマンドの行は、`[Ex mode]` のバッファに insert で打つ。モード名は `insert` なので、キーは IME に通す。かなモードの IME では、Ex モードで打つコマンドが変換に入る。
- nvim 0.12.7 の Ex モード (`gQ`) は、`:` の cmdline だった。キーは生で届いた。0.13.0 の `gQ` は multicursor の操作で、Ex モードに入らない ([D7](decisions.md#nvim-013-の-ex-モード))。
- `confirm qa` の問い合わせも生のキーで受けるので、IME がかなモードのままでも `y`、`n`、`c` で答えられる。
- cmdline を出てから `mode_change` が届くまでの間は、モード名が cmdline のままで、種類が空文字列になる。その間のキーは生で送るので、`:` のコマンドを実行している間に打ったキーは IME に渡らない ([D7](decisions.md#cmdline-を出てから-mode_change-が届くまで))。
- 表で IME になるキーでも、preedit がないときの `<Esc>` (keyCode 0x35) は生で送る。修飾キーは問わない。macSKK が `insertText` で確定する ESC は、ビューに届かないからである ([D22](decisions.md#d22-preedit-のない-esc-は-ime-に通さない))。preedit があるときの `<Esc>` は IME に通し、未確定の文字列の扱いを IME に任せる。

### cmdline の種類

`mode_change` は `:` でも `/` でも `cmdline_normal` になるので、モード名だけでは cmdline の種類が分からない。GUI は attach の後に、`crates/core/src/cmdtype_hook.lua` を `nvim_exec_lua` で nvim に入れる。引数は GUI のチャンネル番号である。

```lua
local chan = ...
local group = vim.api.nvim_create_augroup("neovim_gui_cmdtype", {})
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

- フックの autocmd は、`neovim_gui_cmdtype` のグループに入れる。`nvim_create_augroup` は、同じ名前のグループにある autocmd を消す。init.lua は、`NeovimGuiOpen` の autocmd を `neovim_gui` のグループに入れることがある。フックが `neovim_gui` のグループを作ると、attach の前に init.lua が入れた autocmd が消える。nvim 0.13.0 で、`neovim_gui` のグループの User autocmd が、フックの後に 1 つから 0 になった (1 回)。
- 通知は、同じ操作の `mode_change` より前に届く。`:`、`/`、`?`、`<C-o>:`、`input()` で確認した。
- `<C-r>=` のように cmdline の中で別の cmdline に入ると、通知は内側の種類を送り、出ると外側の種類に戻す。
- nvim は、コマンドを実行する前に `CmdlineLeave` を起こす。フックはそこで種類を空文字列にして知らせる。`mode_change` は、nvim が次に `flush` するまで届かない。その間、モード名は cmdline のままで、種類は空文字列である ([D7](decisions.md#cmdline-を出てから-mode_change-が届くまで))。
- フックが入る前に cmdline に入った場合も、種類は空文字列である。どちらの場合も、生のキーで送る。
- `nested` のない autocmd の中で開いた cmdline では、フックの autocmd が 1 つも起きない。Vim の autocmd は、`nested` がなければ、中のコマンドが起こすイベントを起こさない。`nested` は外の autocmd の設定なので、フックの側では変えられない。その cmdline の間、GUI は入る前の種類を持ち続ける。たとえば `:w` の `BufWritePre` の autocmd が `input()` を開くと、種類は空文字列のままで、キーは生で届く。そのプロンプトでは、日本語を打てない。nvim 0.12.7 で 3 回確かめた。この制限は直していない (issue #147)。
- cmdwin は、nvim 0.13.0 では通常のバッファと窓である。`q:` と `q/` は `CmdlineEnter` を起こさない。種類は空文字列のままで、cmdwin の中のキーは、通常のバッファと同じ経路で届く。
- `/` と `:` の cmdline の中で `<C-f>` を押すと、nvim は `CmdlineLeave` を起こし、フックは種類を空文字列にして知らせる。
- cmdwin の行で `<CR>` を押すと、nvim はその行を cmdwin の種類の cmdline として実行し、`CmdlineEnter` と `CmdlineLeave` を起こす。`<C-f>` で開いた cmdwin で `<C-c>` を押すと、元の cmdline に戻り、`CmdlineEnter` が起きる。
- どの流れも、最後は種類が空文字列になる。フックのスタックはずれない。
	- 2026-12-11 に、Homebrew の nvim 0.13.0 を `golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、GUI と同じ要求とフックで 40 列 10 行の UI として attach した。
	- 6 つの流れを確かめた。`q:` から `:q<CR>`、`q:` で行を書いて `<CR>`、`q/` で行を書いて `<CR>`、`/ab` から `<C-f>` と `<CR>`、`/ab` から `<C-f>` と `<C-c>`、`:echo 2` から `<C-f>` と `<CR>` である。各流れを 3 回測り、どれも同じだった。
	- 各流れの後に `:` と `<Esc>` を送り、種類が `:` から空文字列に戻ることで、スタックがずれていないことを確かめた。`<C-c>` の流れでは、`:` は `/` の cmdline の文字になり、`<Esc>` で空文字列に戻った。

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
| `setMarkedText(s, selected)` | `Acted` | `s` から制御文字を除く。空なら、preedit があれば消す。空でなければ preedit を `s` にし、選んだ範囲を `selected` にする (R4.8、[D65](decisions.md#d65-変換中の文節はime-が選んだ範囲を反転して描く))。`selected` は、制御文字を除く前の `s` の UTF-16 単位で数える。範囲の始まりは、除く前の `s` の先頭から `location` までにある UTF-16 単位のうち、制御文字でないものの数にする。範囲の終わりは、同じ数え方で、先頭から `location + length` までの数にする。どちらの端も、`s` の末尾を超えるなら preedit の長さになる。 |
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
| `firstRectForCharacterRange` | 範囲を無視し、preedit の開始位置のセルの矩形をスクリーン座標で返す。幅と高さは 1 セル分にする。カーソルが拡大の並びの上にあるときは、[並びの上の preedit](#並びの上の-preedit-r98-r99) の矩形を返す。 |
| `attributedSubstringForProposedRange` | nil。 |
| `characterIndexForPoint` | `NSNotFound`。 |
| `validAttributesForMarkedText` | 空の配列。 |

macSKK は候補ウィンドウの位置を `attributes(forCharacterIndex: 0, lineHeightRectangle:)` で問い合わせる。範囲を無視して preedit の開始位置を返せば、候補は preedit の下に出る。

preedit の開始位置は、preedit の最初の文字のセルである。ふつうは最後に描いたフレームのカーソルのセルで、preedit を左にずらしたときは、ずらした後のセルである ([preedit](#preedit-r43-r48-r49))。preedit がないときと、最後に描いたフレームのカーソルが grid の外で preedit を描かないときは、そのカーソルのセルを使う。まだフレームを描いていないときと、フォントか表示倍率が変わってから次のフレームを描くまでは、`Ui::cursor` のセルを使う。

### 生のキーの記法 (R3.3)

生のキーは nvim のキー記法にする。結果は、nvim が `getcharstr(-1, {simplify = false})` で受け取り `keytrans()` したときに同じ文字列に戻る形にする。

| 入力 | 送る文字列 |
|---|---|
| 修飾なし、または Shift だけの印字可能な文字 | `characters` の文字。`<` は `<lt>` に、`\` は `<Bslash>` に、`\|` は `<Bar>` にする。 |
| Ctrl と英字 | 英字を大文字にする。Shift があれば `S-` を付ける。例は `<C-A>` と `<C-S-A>`。 |
| Ctrl と英字以外 | `charactersIgnoringModifiers` の文字。Shift はその文字に含まれるので `S-` は付けない。例は `<C-;>` と `<C-:>`。 |
| Option と文字 | `charactersIgnoringModifiers` の文字。例は `<M-x>` と `<M-X>`。 |
| Cmd と文字 | `charactersIgnoringModifiers` の文字。例は `<D-s>` と `<D-S>`。 |
| 特殊キー | keycode で決めた名前。Shift があれば `S-` を付ける。例は `<Esc>`、`<S-Tab>`、`<C-CR>`、`<S-F12>`。 |
| 修飾キーだけ、または変換できない文字 | 何も送らない。 |

- 修飾の順序は `M-`、`C-`、`S-`、`D-` にする。例は `<M-C-S-D-A>`。
- 修飾付きの `<` は `lt` と書く。例は `<C-lt>`。
- `\` と `|` は、修飾の有無にかかわらず `Bslash` と `Bar` と書く。例は `<Bslash>`、`<C-Bslash>`、`<M-Bar>`。`keytrans()` がこの形に戻すからである。nvim 0.13.0 の `keytrans()` は、修飾なしの `\` と `|` も `<Bslash>` と `<Bar>` に戻す。0.12.7 は `\` と `|` のまま戻した。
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
- nvim がまだ読んでいない入力は、記法を展開した後で 16,368 バイトまでである。GUI は、`nvim_input` の返事を読まない。超えた分は送り直さず、何も知らせずに失われる ([D62](decisions.md#d62-nvim_input-が受け付けなかった分は送り直さない))。

## マウス (R11)

GUI は、マウスの操作を `nvim_input_mouse` で nvim に送る。操作の意味は、nvim の `mouse`、`mousescroll`、`mousetime`、`mousemoveevent` と、init.lua のマッピングが決める。GUI は、文字を選ぶことも、自分でスクロールすることもしない ([D68](decisions.md#d68-マウスはnvim-が-mouse_on-を送っている間だけ送る))。

### 送るとき (R11.2)

- GUI は、`Ui::mouse` が true のときだけ、ボタンを押す操作、ホイール、ポインタの移動を送る。`Ui::mouse` は、nvim が最後に送った `mouse_on` か `mouse_off` を表す。
- 押したボタンのドラッグと離す操作は、`Ui::mouse` が false になっても送る ([ボタン](#ボタン-r111-r117-r118))。
- GUI は、送るかどうかを操作のたびに、最後に扱ったメッセージの後の `Ui::mouse` で決める。`Input` がモードを読むのと同じである。
- nvim は、attach の直後と、`mouse` が変わったときと、`mouse` に含まれないモードとの間を移ったときに、`mouse_on` か `mouse_off` を送る。`mouse` が空なら、どのモードでも `mouse_off` である。
- terminal モードでは、normal モードと同じく、`mouse` の `n` で決まる。`mouse` には、terminal モードのフラグがない。normal モードから terminal モードに入るときは、nvim はどちらも送らない ([D68](decisions.md#mouse_on-と-mouse_off-が届くとき))。
- nvim 0.13.0 は、`mouse` が空でも、`nvim_input_mouse` のクリックでカーソルを動かし、ホイールでスクロールする。GUI が `mouse_off` を無視すると、init.lua で `mouse` を空にしても、マウスが効いてしまう ([D68](decisions.md#mouse-が空でも-nvim-は動く))。

### ボタン (R11.1, R11.7, R11.8)

| AppKit のメソッド | `Button` |
|---|---|
| `mouseDown:`、`mouseDragged:`、`mouseUp:` | `Left` |
| `rightMouseDown:`、`rightMouseDragged:`、`rightMouseUp:` | `Right` |
| `otherMouseDown:`、`otherMouseDragged:`、`otherMouseUp:` | `buttonNumber` が 2 なら `Middle`、3 なら `X1`、4 なら `X2`。ほかの番号は送らない |

- `…Down:` は `Press`、`…Dragged:` は `Drag`、`…Up:` は `Release` である。
- 送るかどうかは、`crates/core` の `mouse::Pointer` が決める ([core の公開 API](#core-の公開-api))。`Pointer` は、`Press` を送ったボタンを覚える。
- `Press` は、`Ui::mouse` が true のときだけ送る。送ったら、そのボタンを押したボタンとして覚える。押したボタンの `Press` がまた届いたら、前の `Release` が届かなかったものとして、そのボタンを忘れてから、新しい `Press` として扱う。このとき `Ui::mouse` が false なら、新しい `Press` も送らないので、そのボタンは押したボタンでなくなる。
- `Drag` と `Release` は、押したボタンのものだけを送る。`Ui::mouse` が false になっても送る。nvim は、押したボタンを離す操作をいつも受け取る。`Release` を送ったら、そのボタンを忘れる。
- 2 つのボタンを同時に押したときは、ボタンごとに覚える。
- GUI は、`Drag` を、前の操作と同じセルでも送る。nvim 0.13.0 は、前の `Press`、`Drag`、`Release`、`Move` と同じセルの `Drag` と `Move` を捨てる。GUI は、最後に送ったセルを覚えない ([D68](decisions.md#同じセルの-drag-と-move))。
- GUI は、クリックの回数を数えない。`Press` と `Release` を、操作のたびに送る。nvim は、`mousetime` の間に同じ位置で続いたクリックを、ダブルクリックとトリプルクリックにする ([D68](decisions.md#nvim-が決めること))。
- ビューは、`acceptsFirstMouse:` で NO を返す。AppKit の既定の値である。key でないウィンドウのクリックは、ウィンドウを key にするだけで、`mouseDown:` に届かない。ほかのアプリから戻るときのクリックで、カーソルが動かない。そのクリックの `mouseUp:` が届いても、`Press` を送っていないので、`Pointer` は `Release` を送らない。
- `rightMouseDown:` では、AppKit の既定の動作を呼ばない。既定の動作は、ビューのメニューを探す。GUI はメニューを持たない ([ウィンドウとアプリ](#ウィンドウとアプリ-r55-r6))。
- Ctrl を押した左クリックも、`Left` に `C-` を付けて送る。GUI は、これを右クリックに変えない。nvim では、`<C-LeftMouse>` と `<RightMouse>` は別の操作である。

### ポインタの移動 (R11.4)

- ボタンを押さずにポインタを動かした操作は、`Ui::mousemoveevent` と `Ui::mouse` が true のときだけ、`Move` として送る。同じセルの中の移動も送る。捨てるのは nvim である ([ボタン](#ボタン-r111-r117-r118))。
- `Move` は、押したボタンがあっても送る。ボタンを押している間は、AppKit は `mouseMoved:` を届けず、`…Dragged:` を届ける。押したボタンがあるのに `mouseMoved:` が届くのは、そのボタンの `…Up:` が届かなかったときである ([D68](decisions.md#送るかどうかを-core-で決める))。
- ビューは、`mouseMoved`、`activeInKeyWindow`、`inVisibleRect` を指定した `NSTrackingArea` を持つ。ウィンドウが key のときだけ、`mouseMoved:` が届く。
- nvim 0.13.0 は、`mousemoveevent` が off でも、`Move` を `<MouseMove>` として扱う。`:help 'mousemoveevent'` は、ポインタの移動が保留中のマッピングを打ち切ることがあると書いている。nvim 0.13.0 でも、`Move` は保留中のマッピングを打ち切った。GUI がいつも `Move` を送ると、`mousemoveevent` を off にしても、マッピングが打ち切られる ([D68](decisions.md#nvim-が決めること))。

### 位置 (R11.3)

GUI は、ポインタの位置を、最後に描いたフレームのセルに直して送る。計算は、`crates/core` の `mouse::cell` が行う ([core の公開 API](#core-の公開-api))。

- GUI は、ポインタの位置を、操作の `NSEvent` の `locationInWindow` から求める。ビューの座標に直し、ビューの左上からのポイント数にする。
- そのポイント数に表示倍率を掛け、小数点以下を切り捨てて整数にし、四辺の余白 `p` を引く ([セルの位置](#セルの位置))。その値を、`x` と `y` として `mouse::cell` に渡す。
- 表示倍率は、操作が届いたときのウィンドウの `backingScaleFactor` である。これはレイヤーの `contentsScale` と同じなので、表示倍率が変わった後も、ポインタの下に見える前のフレームの画素を指す ([ビューとレイヤー](#ビューとレイヤー-r46-r47-r56))。
- `mouse::cell` は、まず `x` を 0 から `cols × cell_width − 1` に、`y` を 0 から `rows × cell_height − 1` に収める。grid の外の位置は、いちばん近い grid の中の位置になる。nvim は、grid の外の位置を無視するからである ([D68](decisions.md#nvim-が決めること))。
- 次に、`floor(y / cell_height)` 行目、`floor(x / cell_width)` 列目のセルを選ぶ。
- 選んだセルの [役](#拡大の並び-r92r94) が並びなら、そのセルを含む並びの規則で送る。セルを含む並びとは、そのセルの列を列の範囲に含み、文字の行か予約行がそのセルの行である並びである。
	- 行は、選んだセルが予約行にあっても、並びの文字の行にする。
	- 列は、並びの左端からのピクセル数 `x − c × cell_width` を区間に含む文字の列にする。c は並びの最初の列である。
	- そのピクセル数が最後の文字の区間の右端以上なら、列だけを選んだセルの列のままにする。行は、この場合も文字の行である。
- 選んだセルの役が重ねか通常なら、選んだセルのまま送る。画像のセルと縮小の文字のセルも、通常のセルである。
- たとえば、2 倍の見出し `AB` の `B` の区間は、並びの左端から `2 × cell_width` ピクセルから `4 × cell_width` ピクセルまでである。予約行でも文字の行でも、この区間の上では、`B` のセルを送る。
- 選んだセルのまま送ると、ポインタの下に描いた文字と違う文字に、カーソルが移る。nvim 0.13.0 は、`A` の右の空きセルのクリックで、カーソルを `B` に置く。予約行のクリックでは、列に関係なく、カーソルを行の先頭に置く ([D68](decisions.md#拡大の並びの上のクリック))。
- `mouse::cell` には、最後に描いたフレームの grid の大きさ、セルの大きさ、拡大の並びを渡す。`flush` の間の `Ui` は、通知の途中の状態かもしれないからである (R2.2)。

### ホイール (R11.5)

GUI は、`scrollWheel:` の量を、`Wheel` の操作の回数に直して送る。計算は、`crates/core` の `mouse::Scroll` が行う。

- GUI は、`Ui::mouse` が true のときだけ、量を `mouse::Scroll` に渡す。false の間の量は、足さずに捨てる。
- `scrollWheel:` が届けば、ウィンドウが key でなくても送る。
- 縦と横の量のうち、絶対値の大きいほうの軸だけを使う。同じなら縦を使う。もう 1 つの軸の量は捨てる。捨てた軸の足した値は、変えずに残す。どちらの量も 0 なら、何も送らない。
- 縦の量が正なら `Up`、負なら `Down` を送る。横の量が正なら `Left`、負なら `Right` を送る。量は、`scrollingDeltaX` と `scrollingDeltaY` である。
- `hasPreciseScrollingDeltas` が false なら、量は行の数である。マウスのホイールがこれに当たる。GUI は、量の絶対値を四捨五入した回数を送る。四捨五入して 0 になるときは、1 回送る。
- `hasPreciseScrollingDeltas` が true なら、量はポイント数である。トラックパッドがこれに当たる。GUI は、縦の量をセルの高さのポイント数で、横の量をセルの幅のポイント数で割り、`mouse::Scroll` に渡す。ポイント数は、[セルの大きさ](#セルの大きさ-r101-r102) で client info に入れる値と同じである。[位置](#位置-r113) と違い、最後に描いたフレームのセルは使わない。量は、画面の位置を指さないからである。
- `mouse::Scroll` は、トラックパッドの量を軸ごとに足していく。足した値の整数部分の回数を送り、送った分を足した値から引く。マウスのホイールの量は、足した値を変えない。
- 足した値と符号の違う量が来たら、その軸の足した値を 0 に戻してから足す。`phase` が `began` の `scrollWheel:` では、両方の軸の足した値を 0 に戻す。指を離した後の慣性の量も、同じく足す。
- 1 回の操作でスクロールする行と列の数は、nvim の `mousescroll` が決める。既定の `ver:3,hor:6` では、トラックパッドで指をセル 1 つ分動かすと、3 行スクロールする。指の動きと行を揃えたければ、init.lua で `mousescroll` を `ver:1,hor:1` にする。
- 送る位置は、ポインタの下のセルである。nvim は、その位置のウィンドウをスクロールする。
- GUI は、縦と横の量を入れ替えない。Shift を押したホイールも、届いた量のとおりに送る。
- 向きと換算は、まだ実機で確かめていない ([D68](decisions.md#ホイールの換算))。

### 修飾キー (R11.6)

- `modifier` は、[生のキーの記法](#生のキーの記法-r33) と同じ順で、Option を `M-`、Ctrl を `C-`、Shift を `S-`、Cmd を `D-` にしてつなげた文字列である。Shift と Cmd なら `S-D-` である。修飾キーがなければ、空文字列である。
- 修飾キーは、操作の `NSEvent` の `modifierFlags` から読む。
- `:help 'mouse'` は、Shift を押すとマウスを一時的に無効にできると書いている。GUI は文字を選ばないので、無効にしても使い道がない。GUI は、Shift を押した操作も `S-` を付けて送る。

### リンク (R11.9)

- GUI は、リンクを開かない。開くかどうかと開き方は、nvim と init.lua が決める ([D68](decisions.md#リンクを開く)、[D69](decisions.md#d69-osc-8-のリンクはinitlua-が-gui-に-url-を尋ねて開く))。
- nvim 0.13.0 の `mousemodel` の既定は `popup_setpos` である。URL の上で右クリックすると、nvim が描くメニューに「Open in web browser」が出る。選ぶと、nvim が `vim.ui.open` で開く。init.lua は要らない。
- nvim の `gx` は、LSP のリンク、`url` を持つ extmark、treesitter の `url` から URL を探す。どれもなければ、カーソルの下の文字列をファイル名として開く。
- `:terminal` の OSC 8 のリンクは、`gx` では開けない。`gx` は、リンク先の URL ではなく、見えている文字列を開こうとする。
- nvim は、OSC 8 のリンク先と、extmark と treesitter の `url` を、`hl_attr_define` の `rgb_attr` の `url` で GUI に送る。GUI は、`url` を hl の表に覚える。描きはしない。
- nvim から `neovim_gui_url` の要求が届いたら、GUI は、`[1, msgid, nil, url]` で返事をする。引数は、grid の行と列の 2 つの整数で、0 から数える。`url` は、そのセルの hl の `url` の文字列である。`url` がないセルと grid の外のセルでは、nil を返す。
- 引数が 2 つの 0 以上の整数でなければ、`[1, msgid, "neovim_gui_url takes a row and a col", nil]` で返事をする。
- GUI は、ほかの要求と同じく、届いた順にメッセージを扱った後の grid で答える。要求より前に届いた `grid_line` は、`flush` の前のものも答えに入る。
- 次の init.lua は、Cmd+クリックで GUI に URL を尋ねる。URL があれば `vim.ui.open` で開き、なければ `gx` に回す。GUI の返事で開いたときは、terminal モードのまま残る。`gx` に回すと、normal モードに移る。

```lua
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
	local keys = vim.api.nvim_get_mode().mode == "t" and "<C-\\><C-n><LeftMouse>gx" or "<LeftMouse>gx"
	vim.api.nvim_feedkeys(vim.keycode(keys), "m", false)
end)
vim.keymap.set({ "n", "t" }, "<D-LeftDrag>", "<Nop>")
vim.keymap.set({ "n", "t" }, "<D-LeftRelease>", "<Nop>")
```

- 例は、`<D-LeftDrag>` と `<D-LeftRelease>` を `<Nop>` に対応付ける。対応付けないと、nvim 0.13.0 は、terminal モードで、その操作をマウスの操作として `:terminal` のプログラムに送る。押した操作はマッピングが受け取っているので、プログラムには、`<D-LeftRelease>` がポインタの移動として届く。
- Claude Code は、ポインタがリンクの上に来ると、リンク先を 1 行上に表示する。`mousemoveevent` が off なら、その後のポインタの移動は届かない。そのため、`<D-LeftRelease>` を送ると、表示が残る。

### preedit があるとき

- GUI は、マウスの操作で preedit を変えず、IME の marked text も破棄しない。
- マウスの `NSEvent` は、`NSTextInputContext` の `handleEvent:` に渡さない。IME は、マウスの操作を受け取らない。
- クリックでカーソルが動けば、preedit は、次のフレームで新しいカーソルの位置に描く ([preedit](#preedit-r43-r48-r49))。
- クリックでモードが変われば、[IME を通すときの扱い](#ime-を通すときの扱い-r34r38) の規則で preedit を破棄する。

## 描画 (R4)

- CAMetalLayer にインスタンス描画で描く。1 フレームは、インスタンスの列 1 つを、列の順に描く。
- インスタンスは、ピクセルの矩形、atlas の矩形、色、種類を持つ。種類は、単色の矩形、色で塗る atlas の形、色のまま描く atlas の形、[画像の切れ端](#描き方-r107-r108-r1010) の 4 つである。画像の切れ端は、atlas の矩形の代わりに、画像のテクスチャの矩形を持つ。
- テクスチャの矩形は、テクスチャの幅と高さを 1 とした値である。画像の切れ端は、画像の `id` も持つ。描くときに、`id` でテクスチャを選ぶ。
- 画像の切れ端は、画像ごとにテクスチャが違うので、画像ごとに 1 回のインスタンス描画で描く。ほかのインスタンスは、列の中で切れ端に区切られた範囲ごとに、1 回のインスタンス描画で描く。画像のセルがなければ、1 フレームは 1 回のインスタンス描画である。
- セルの背景、下線、取り消し線、上線、カーソル、[ブロック要素](#ブロック要素-r410)、[罫線](#罫線-r411)は単色の矩形である。ただし、罫線の弧の曲がった部分と斜線は atlas の形である。ほかの文字と波線も atlas の形である。
- インスタンスは、セルの背景、画像の切れ端、文字、下線と波線と取り消し線と上線、カーソルの矩形、カーソルの中の文字の順に並べる。後のインスタンスが前のインスタンスの上に重なる。深度は使わない。拡大の並びがあれば、[並びを描く](#並びを描く-r92-r93-r94-r96) の順にする。
- フレームは既定の背景色で塗ってから描く。背景色が既定の背景色と同じセルには、背景の矩形を出さない。ただし、[拡大の並び](#拡大の並び-r92r94) の重ねのセルは、背景の矩形を出す。
- ブロック要素と罫線を除き、文字の形は CoreText でラスタライズし、[atlas](#atlas) に入れる。
- shaping は、1 つのセルの文字の中だけで行う ([書体と装飾](#書体と装飾-r44-r54))。セルをまたぐ合字は使わない。
- grid と preedit のセルの文字が空白 (U+0020) 1 つなら、文字の形を描かない。この文字は atlas のキーにしない。grid のセルの多くは空白なので、空白のたびにキーを探すのを省く。
- 全角文字は、`grid_line` で右側のセルが空文字列になっている場合に、2 セル分の幅で描く。
- 最初は、描く `flush` のたびに全セル分のインスタンスを作り直す。差分だけを描く仕組みは、遅いと測れてから入れる。
- インスタンスの列は、`Ui`、フォントの大きさ、atlas から作る。Metal を呼ばないので、単体テストで確かめられる。
- 最後に作ったインスタンスの列は、次に作るまで残す。列は、カーソルのインスタンスがどこにあるかも覚える。preedit は、その列からカーソルのインスタンスを除き、後に preedit のインスタンスを足して描き直す。`flush` の間の `Ui` は通知の途中の状態かもしれないので、そこから列を作り直さない (R2.2)。
- preedit は描画の最後にカーソル位置へ重ねて描き、下線を付ける。規則は [preedit](#preedit-r43-r48-r49) にある。
- 描く `flush` は [描く flush](#描く-flush-r47) で決める。

### 描く flush (R4.7)

GUI は、大きさを伝える要求として最後に送った `UiAttach` か `TryResize` について、返事が届いたかどうかを覚える。手元の最後の `flush` を扱ったとき、次のどちらかなら描く ([スレッド](#スレッド-r25-r26))。

- `Ui::size` が、最後に送った大きさと一致する。
- 最後に送った大きさの要求の返事が、すでに届いている。

描かない `flush` では、前のフレームを残す。

- nvim は、送った大きさを受け付けないことがある。列は 12 より少なくならない。行の下限は、`cmdheight`、`laststatus`、`showtabline`、ウィンドウの分割で変わる ([D15](decisions.md#d15-nvim-が決めた大きさでも描く))。nvim は返事の後にもう 1 つ `flush` を送るので、GUI はその `flush` から nvim が決めた大きさで描く。
- `:set lines` と `:set columns` でも、nvim は grid の大きさを自分で変える。GUI がその `flush` で大きさを送り直したときは、その `flush` は描かない。すでに 1 回送り直していて送り直さなかったときは、返事がすでに届いているので描く ([nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65))。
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
- 文字の形は、送り幅の中央がセルの横幅の中央に来るように置く。全角文字では、2 セル分の横幅の中央に合わせる。
- 送り幅の左端は、横幅の左端から `round((横幅 − 送り幅) / 2)` ピクセルの位置にある。この値を、ずれと呼ぶ。`round` は小数点以下を四捨五入する。負の値は、絶対値を四捨五入する。たとえば `round(0.25)` は 0、`round(−0.5)` は −1 である。
- GUI が描く形 (波線、罫線の弧の曲がった部分、斜線) も、文字の形と同じ規則で置く。これらの形の送り幅は、形を描く横幅である。そのため、ペンは横幅の左端に来る ([D45](decisions.md#d45-atlas-の形はどれもペンの位置から置く))。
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

U+2500 から U+257F の 128 文字を、この文書では罫線と呼ぶ。罫線は、フォントの字形を使わず、GUI が決めた太さの線で描く。フォントの字形の大きさはセルの大きさと合わないので、行の境目で縦線が途切れるからである ([D38](decisions.md#d38-罫線はフォントの字形でなく矩形と弧で描く))。斜線も、同じ理由で GUI が描く ([D44](decisions.md#d44-斜線もフォントの字形でなく線で描く))。

- セルの文字が罫線の 1 文字だけなら、この規則で描く。後ろに幅 0 の文字が続くセルは、ほかの文字と同じくフォントの字形で描く。
- 全角文字の左半分なら、2 セル分の横幅を 1 つのセルの幅として扱う。nvim 0.12.6 は、`ambiwidth=double` のとき、罫線のうち 112 文字を 2 セルで送る。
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

罫線は、次の 5 種類に分かれる。

| 種類 | 文字 |
|---|---|
| 細線と太線 | U+2500 から U+2503、U+250C から U+254B、U+2574 から U+257F |
| 破線 | U+2504 から U+250B、U+254C から U+254F |
| 二重線 | U+2550 から U+256C |
| 弧 | U+256D から U+2570 |
| 斜線 | U+2571 から U+2573 |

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

斜線は、セルの角と角を結ぶ、太さ `t` の直線である。

- `╱` U+2571 は、セルの左下の角と右上の角を結ぶ。
- `╲` U+2572 は、セルの左上の角と右下の角を結ぶ。
- `╳` U+2573 は、この 2 本の線を重ねる。
- 全角文字では、2 セル分の横幅の角を結ぶ。
- 太さ `t` は、線に垂直な向きに測る。
- 線は、角を結ぶ直線までの距離が `t / 2` 以下の点のうち、セルの左端と右端の間にある点を占める。
- 線は、セルの上端と下端では切らない。そのため、角の近くで、上と下の行に少しはみ出す。
- 線の形は、幅 `w`、高さ `h + 2e` の矩形に入る。矩形の上端は、セルの上端から `e` ピクセル上にある。`w` は線を引く横幅、`h` はセルの高さである。`e` は `t × √(w² + h²) / (2w)` の小数点以下を切り上げた値である。
- 斜めに隣り合うセルの斜線は、同じ直線の上にある。角の近くの線は、左の列にある部分を左のセルが、右の列にある部分を右のセルが描く。そのため、行の境目で隙間なくつながる。
- 形は、CoreGraphics でアンチエイリアスをかけて描き、[atlas](#atlas) に入れる。形は前景色で塗る。
- 形が atlas に入らないときは、何も描かない。

破線と斜線を除く罫線では、セルの辺に届く線は、その向きの腕の帯とちょうど同じ範囲を占める。腕のない向きの辺には、線は届かない。そのため、隣のセルの罫線とは、向かい合う腕の種類が同じなら隙間なくつながる。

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
- 1 つのセルの文字は、CoreText の CTLine で 1 行に並べてから描く。属性は、その書体のフォントと、true にした `kCTForegroundColorFromContextAttributeName` である ([D53](decisions.md#d53-1-つのセルの文字はcoretext-の-ctline-で並べて描く))。
- CTLine は、文字を run に分け、run ごとにフォントを選ぶ。書体のフォントにない文字は、CoreText が選んだ代わりのフォントの run になる。
- 行は `CTLineDraw` で描く。`kCTForegroundColorFromContextAttributeName` があるので、行は context の塗りの色で描かれる。
- 各 run は、その run のフォントで、CTLine が決めた字形と位置に描かれる。国旗、ZWJ の絵文字、肌の色の付いた絵文字、keycap は、1 つの字形になる。「か」と U+309A のように合成した文字がない並びも、フォントが字形と位置を決める。
- 形の範囲は、`CTLineGetImageBounds` が返す行のインクの範囲から求める。
- セルの送り幅は、`CTLineGetTypographicBounds` が返す行の幅である。
- 合成するかどうかは、書体と同じにする。代わりのフォントの run も、書体にない性質を合成する。
- 色付きかどうかは、行の各 run の属性にあるフォントで決める。どの run のフォントも `kCTFontTraitColorGlyphs` を持つときだけ、セルの文字を色付きの文字として描く。持たない run が 1 つでもあれば、前景色で塗る文字として描く。色付きとして描くと、色付きでない字形は、どの背景にも白で描かれる。前景色で塗ると、絵文字は前景色の形として見える。
- 1 つのセルの文字が複数の文字からなるときは、CTLine に渡す前に NFC に正規化する。「か」と結合用の濁点 (U+3099) は、「が」になる。macOS のファイル名は、濁点を分けて持つことがある。nvim は、この 2 文字を 1 つのセルに入れて送る ([D47](decisions.md#d47-複数の文字からなるセルは-nfc-に正規化して描く))。
- CTLine は、分けた文字も合成した文字と同じ字形と位置に描く。ただし、行の幅は、浮動小数点の最後の桁で違うことがある。正規化すると、分けた文字のセルは、合成した文字のセルと送り幅まで一致する ([D53](decisions.md#d53-1-つのセルの文字はcoretext-の-ctline-で並べて描く))。
- 1 文字のセルは正規化しない。NFC は、互換漢字を別の文字に変えるからである。たとえば、U+FA19 は U+795E の「神」になる。
- 下線の位置と太さは、`CTFontGetUnderlinePosition` と `CTFontGetUnderlineThickness` に従う。位置は線の中央を表す。太さはピクセルに丸め、1 ピクセルより細くしない。
- 波線は正弦波で、1 周期がセルの幅である。山から谷までの高さは、セルの幅の 1/4 である。中央と線の太さは下線と同じにする。
- 波線は、1 セル分の形を atlas に 1 つだけ入れ、各セルにそのまま描く。どのセルも同じ幅なので、隣のセルの波と途切れずにつながる。
- 1 セル分の形のキーは、[並びの波線](#並びを描く-r92-r93-r94-r96) と同じく、横幅のピクセル数、周期の数、倍率の組である。横幅はセルの幅、周期の数は 1、倍率は 1 である。
- 取り消し線は、baseline から x-height の半分の高さに、下線と同じ太さで引く。
- 上線は、セルの上端から下へ、下線と同じ太さで引く。
- `conceal` のセルでは、文字を描かない。ブロック要素と罫線も描かない。
- `conceal` のセルでも、背景、下線、波線、取り消し線、上線は描く。WezTerm と同じ描き方である ([D43](decisions.md#conceal))。

### 描かない属性 (R4.4)

`hl_attr_define` の `rgb_attr` には、GUI が描かないキーもある。理由は [D43](decisions.md#描かない属性) にある。

- `blink` は描かない。点滅には、タイマーと定期的な描き直しが要る。点滅はアニメーションなので、[やらないこと](philosophy.md#やらないこと) に当たる。
- `altfont` は描かない。WezTerm、Ghostty、kitty は、どれも元のフォントで描く。
- grid のセルの `blend` は使わない。nvim の TUI も使わない。`winblend` と `pumblend` は、nvim が下の色と混ぜてから送る。`blend` を使うのは、[カーソル](#カーソル-r45-r412) だけである。
- `url` は描かない。GUI は、`url` を覚えて、`neovim_gui_url` の要求に返すだけにする ([リンク](#リンク-r119))。GUI が `url` のセルをクリックで開くのは、マウスの操作の意味を決めることで、[やらないこと](philosophy.md#やらないこと) に当たる。
- `nocombine` は使わない。nvim の TUI も使わない。
- `fg_indexed` と `bg_indexed` は使わない。nvim の TUI は、このとき RGB の代わりに terminal のパレットの番号を送る。GUI にはパレットがないので、`foreground` と `background` の RGB を使う。
- `font` は描かない。nvim 0.13.0 は、`nvim_set_hl` の `font` を、`rgb_attr` の `font` として送る。GUI は、どのセルも `guifont` のフォントで描く。nvim の TUI も使わない。

### カーソル (R4.5, R4.12)

- `Ui::busy` が true の間は、カーソルを描かない。
- カーソルが拡大の並びの上にあるときは、[並びの上のカーソル](#並びの上のカーソル-r97) の規則で描く。
- セルの印が縮小なら、`Block` の中の文字は、[小さく描く文字](#小さく描く文字-r911) の大きさと位置で描き直す。
- 画像のセルなら、`Block` の中の文字を描き直さない ([描き方](#描き方-r107-r108-r1010))。
- カーソルの位置が grid の外なら、カーソルを描かない。
- `Ui::cursor_hl` の `blend` が 100 なら、カーソルを描かない。nvim の TUI も、このときカーソルを隠す ([D43](decisions.md#カーソルの-blend))。100 より小さい `blend` は使わない。
- `Block` はセル全体を覆う矩形である。`Vertical(n)` はセルの左端から幅の n % の矩形で、`Horizontal(n)` はセルの下端から高さの n % の矩形である。幅と高さは 1 ピクセルより細くしない。
- カーソルのセルが全角文字の左半分なら、`Block` と `Horizontal` は 2 セル分の幅にする。
- `Ui::cursor_hl` が `None` なら、カーソルの前景色はセルの背景色、カーソルの背景色はセルの前景色である。`Some` なら、その hl から [色](#色-r44-r46) の規則で前景色と背景色を決める。
- 矩形はカーソルの背景色で塗る。`Block` では、その中の文字をカーソルの前景色で描き直す。
- セルの hl が `conceal` なら、`Block` の中の文字は描き直さない。bold と italic と同じく、`Ui::cursor_hl` ではなくセルの hl で決める。

### preedit (R4.3, R4.8, R4.9)

- カーソルが予約行のある拡大の並びの上にあるときは、[並びの上の preedit](#並びの上の-preedit-r98-r99) の規則で描く。以下は 1 倍の preedit の規則である。
- preedit は、最後に描いたフレームのカーソルのセルから、右へ 1 文字ずつ並べる。
- preedit と、その右隣の 1 セルが grid の右端を超えるなら、preedit 全体を左にずらす。右隣の 1 セルが grid の最後の列に来るまでずらす ([D37](decisions.md#d37-右端に収まらない-preedit-は左にずらす))。
- 右隣の 1 セルは、preedit の末尾のカーソルを置く場所である。選んだ範囲があってカーソルを描かないときも、同じだけずらす。
- grid の左端より左にはずらさない。左端から並べても収まらない preedit は、左端から並べる。
- 各文字の幅は、`unicode-width` crate の `UnicodeWidthChar::width` で決める。2 なら 2 セル、1 なら 1 セルを使う。0 の文字は、直前の文字と同じセルに入れる。nvim は preedit を知らないので、grid の全角の規則は使えない。
- 先頭の文字の幅が 0 なら、その文字は 1 セルを使う。
- 文字の形は、grid と同じ atlas から、bold と italic なしで取る。ブロック要素と罫線は、grid と同じ規則で描く。1 つのセルに入れた文字の並びを、1 つのセルの文字として扱う。
- preedit のセルは既定の背景色で塗り、文字を既定の前景色で描き、既定の前景色で下線を引く。
- preedit の中の位置は、UTF-16 単位で数える。位置は、その位置から始まるセルを指す。その位置がセルの文字の途中なら、次のセルを指す。preedit の末尾なら、preedit の右隣のセルを指す。
- 選んだ範囲のセルは、範囲の始まりが指すセルから、範囲の終わりが指すセルの手前までである。
- 選んだ範囲のセルは、前景色と背景色を入れ替えて描く。セルを既定の前景色で塗り、文字を既定の背景色で描き、既定の背景色で下線を引く ([D65](decisions.md#d65-変換中の文節はime-が選んだ範囲を反転して描く))。
- grid の右端を超える文字は描かない。
- 選んだ範囲のセルがなければ、preedit のカーソルを、範囲の終わりが指すセルに、今のカーソルの形で描く。カーソルの色は、preedit の前景色と背景色を入れ替えたものである。
- 選んだ範囲のセルが 1 つ以上あれば、preedit のカーソルは描かない。範囲の右隣に `Block` を描くと、次の文節の最初の文字を覆うからである ([D65](decisions.md#d65-変換中の文節はime-が選んだ範囲を反転して描く))。
- preedit がある間は、最後に描いたフレームのカーソルを描かない。描くと、preedit が覆わないところにフレームのカーソルが残り、カーソルが 2 つ見える。たとえば、全角文字の上の `Block` は 2 セルを覆う。半角 1 文字の preedit は、そのうち 1 セルしか覆わない。
- カーソルのセルの preedit の文字が 2 セルなら、`Block` と `Horizontal` は 2 セル分の幅にする。
- `Block` では、カーソルのセルの preedit の文字を、カーソルの前景色で描き直す。
- preedit の右隣のカーソルは 1 セル分の幅にする。その下の grid の文字は描き直さないので、`Block` はその文字を隠す。
- 最後に描いたフレームのカーソルが grid の外なら、preedit は描かない。preedit のカーソルは、grid の右端を超えるときと、`Ui::busy` が true のときは描かない。右端を超えるかは、カーソルの形ではなく、カーソルのセルの preedit の文字が使うセルで決める。たとえば、2 セルの文字の 2 セル目が右端を超えるなら、`Vertical` も描かない。
- 「今のカーソルの形」と `Ui::busy` は、最後に描いたフレームの値である。
- preedit が変わったら、`flush` を待たずに、最後に作ったインスタンスの列に preedit を足して描き直す。
- ただし、`insertText` の確定で preedit が消えたときは描き直さない。確定した文字列は、nvim の次の `flush` で grid に入る。描き直すと、preedit も確定した文字列もないフレームが、それまで見える ([D24](decisions.md#d24-確定した-preedit-は次の-flush-まで描く))。
- 経路が IME から生に変わって preedit を破棄したときも、描き直さない。経路が変わるのは nvim のモードか cmdline の種類が変わったときで、その後には nvim の `flush` が来る。preedit は、その `flush` のフレームで消える ([D36](decisions.md#d36-経路の変化で破棄した-preedit-は次の-flush-まで描く))。

### atlas

- atlas は、2048 × 2048 ピクセルの BGRA8 のテクスチャ 1 枚である。
- フォントの字形のキーは「セルの文字、bold、italic」である。
- 値は、どの形でも、atlas の中の矩形、baseline 上のペンの位置から形の左上までのずれ、送り幅、色付きの文字かどうかである。形は [セルの位置](#セルの位置) の規則で置く。
- 形は、表示倍率に合わせて CGBitmapContext にラスタライズする。色付きでない文字は白で描き、alpha を前景色の濃さに使う。
- ラスタライズでは font smoothing を切る。macOS は、透明な context に白で描く文字を、暗い背景の明るい文字として太らせる。alpha はすべての前景色で使うので、明るい背景の暗い文字も太り、細かい線がつぶれる ([D21](decisions.md#d21-文字の形は-font-smoothing-なしでラスタライズする))。
- 色付きの文字かどうかは、[書体と装飾](#書体と装飾-r44-r54) の規則で決める。
- 罫線の弧の曲がった部分と斜線の形は、フォントを使わず、CoreGraphics で描く ([罫線](#罫線-r411))。
- この 2 つの形は、セルの文字でなく、形をキーにして入れる。弧のキーは、2 本の腕の向きと、線を引く横幅のピクセル数である。斜線のキーは、線の向きと、線を引く横幅のピクセル数である。全角文字では、斜線は形が違い、弧の正方形は位置が違うからである。覚えているキーの数には、この 2 つの形のキーも数える。
- 波線の形が空の atlas に入らないときと、CGBitmapContext を作れないときは、その形を描かずに続ける。
- 形は棚に詰める。左から順に並べ、横に入らなければ、下に新しい棚を作る。棚の高さは、その棚で一番高い形に合わせる。形の間は 1 ピクセル空ける。
- 形が下の新しい棚にも入らなければ、新しい棚を作らない。作ると、今の棚の残りに入る後の形が入らなくなるからである。
- atlas が一杯になったら、GPU が前のフレームを描き終えるのを待ってから atlas を空にし、そのフレームを作り直す。作り直しても入らない形は、そのフレームでは描かない。
- 空の atlas にも入らない形は描かない。このとき、atlas は一杯になったとは扱わない。空にしても入らないので、フレームを作り直しても描けないからである。
- 空の atlas にも入らない大きさの形は、ラスタライズもしない。ラスタライズすると、描けない形の画像のメモリを確保するからである。`linespace` が大きいと、斜線の形は atlas より高くなる。
- インクのない文字と、今の atlas に入らない形は、描かないものとしてキーと一緒に覚える。次に atlas を空にするまで、ラスタライズし直さない ([D46](decisions.md#d46-今の-atlas-に入らない形も空にするまで覚える))。
- 形を入れる位置は、atlas を空にするまで、右と下にしか進まない。そのため、今の atlas に入らない形は、空にするまで入らない。
- 覚えているキーが 65536 個以上あるときは、描かないとわかった新しいキーを覚えない。インクのない文字は atlas を使わないので、atlas が一杯にならないまま、キーだけが増え続けることがあるからである。
- このときは、atlas が一杯になったときと同じ手順を踏む。数の根拠は [D31](decisions.md#d31-キーが-65536-個以上あれば描かない新しいキーは覚えない) にある。
- 形を atlas に入れたキーは、キーが 65536 個以上あっても覚えて描く。このキーの数は、atlas の広さで限られるからである。
- 作り直すフレームには、preedit のインスタンスも含む。
- preedit の文字で atlas が一杯になったときも、同じ手順で atlas を空にし、`Ui` からフレームを作り直す。
- 空にした atlas には、grid の形を行の順に詰め直す。詰める順が変わると、前の atlas に入っていた形が入らないことがある。普通の大きさのフォントでは、grid の形だけで atlas が一杯になることはない。
- Menlo 12 で表示倍率が 2 なら、空の atlas に漢字が 6080 個入る ([D31](decisions.md#d31-キーが-65536-個以上あれば描かない新しいキーは覚えない))。200 × 60 の日本語の 1 画面のキーは 371 種類だった ([D46](decisions.md#d46-今の-atlas-に入らない形も空にするまで覚える))。
- preedit だけを描き直すときは、`Ui` が最後の `flush` の時点の状態で、[描く flush](#描く-flush-r47) の条件を満たすときに限り、フレームを作り直す。通知の途中の `Ui` からはフレームを作らないからである (R2.2)。
- preedit を描く前から atlas が一杯なら、フレームを作り直さない。
- フレームを作り直さないときは、入らなかった preedit の文字を描かずに描く。一杯の atlas は、次に描く `flush` で、一杯になったときと同じ手順で空にする。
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
- 表示倍率が変わったら、すぐにレイヤーの `contentsScale` を新しい倍率にする。次のフレームを描くまで、前のフレームの画素は、この倍率でポイントに直して表示される。
- 表示倍率が変わったら、atlas を作り直し、grid の大きさを計算し直す。大きさが変われば `TryResize` を送る。ポイントで見たセルの大きさが、表示倍率で変わることがあるからである ([レイアウト](#レイアウト-r61))。
- 表示倍率が変わってセルの大きさのポイント数が変われば、`SetClientInfo` を送り直す。`TryResize` も送るときは、その後に送る ([セルの大きさ](#セルの大きさ-r101-r102))。画像のテクスチャは作り直さない。
- その後、`Ui` が最後の `flush` の時点の状態で、[描く flush](#描く-flush-r47) の条件を満たしていれば、すぐに描き直す。そうでなければ、次に描く `flush` で描き直す。`TryResize` を送ったときは、nvim が新しい大きさを伝えるまで、条件を満たさない。

## 大きさを変えて描く文字 (R9)

nvim は、大きな文字に要るセルを grid の中に空けて送る。GUI は、印の付いたセルの上に、文字を大きく描く。GUI は配置を決めない。grid の行と列の数も、セルの大きさも変えない ([D49](decisions.md#d49-大きな見出しはnvim-が空けたセルに-gui-が描く))。

本文より小さい文字には、nvim はセルを空けない。GUI は、その文字を、自分のセルの中に小さく描く ([D52](decisions.md#d52-本文より小さい文字はその文字のセルの中に小さく描く))。

印を付けるのは、nvim のプラグインである。この節の規則は、プラグインとの約束である。GUI の規則は、印を付けたのが見出しかどうかを知らない。GUI はプラグインを読み込まない。

参照のプラグインは、別のリポジトリ [gitusp/markdown-style.nvim](https://github.com/gitusp/markdown-style.nvim) にある。

### 約束を知らせる (R9.10)

GUI は、大きさを変えて描く文字の約束に従うことを、client info の属性でプラグインに知らせる ([D51](decisions.md#d51-プラグインは約束を-client-info-の属性で確かめる))。

- `SetClientInfo` は、`nvim_set_client_info` の 5 つ目の引数 `attributes` に、キー `neovim_gui_scale` と値 `"2"` を入れる ([nvim に送る要求](#nvim-に送る要求-r21))。
- 値は、約束の版である。版 2 は、[大きさを変えて描く文字](#大きさを変えて描く文字-r9) の今の規則である。
- 版 1 は、予約行を文字の行のすぐ上に置いた。版 2 は、すぐ下に置く ([D71](decisions.md#d71-予約行は文字の行の下に置く))。GUI は版 1 の印を描かない。版を選ぶ手順もない。
- 約束を変えて、前の版に従うプラグインの印が正しく描かれなくなるなら、版を 1 つ上げる。
- client の名前 `neovim-gui` は、約束を表さない。プラグインは、名前ではなく、この属性を見る。同じ約束に従うほかの GUI も、同じ属性を入れられる。
- プラグインは、`nvim_list_uis()` の各 UI の `chan` を `nvim_get_chan_info` に渡し、返った `client.attributes.neovim_gui_scale` を読む。

```lua
local function scale_contract_version()
	for _, ui in ipairs(vim.api.nvim_list_uis()) do
		local client = vim.api.nvim_get_chan_info(ui.chan).client
		local version = client and client.attributes and client.attributes.neovim_gui_scale
		if version then
			return tonumber(version)
		end
	end
end
```

- GUI は、`SetClientInfo` を最初の要求として送る。nvim は、`nvim_ui_attach` を受け取ってから、`--cmd` と init.lua を読む ([起動の順序](#起動の順序-r11-r12-r18-r19-r47))。そのため、プラグインは、init.lua の中でも属性を読める。
- 属性を入れない UI は、印を読まない。TUI は、空きセルと予約行を、ただの空白として描く。

### 倍率の印 (R9.1)

GUI は `ext_hlstate` で attach する (R2.1)。nvim は、`hl_attr_define` の 4 つ目の引数 `info` に、その hl を作ったハイライトを配列で送る。各要素は map で、`hi_name` にグループの名前がある。GUI は、この名前を倍率の印として読む ([D50](decisions.md#d50-倍率の印はext_hlstate-で届くグループの名前で伝える))。

| `hi_name` | 印 |
|---|---|
| `NeovimGuiScale` の後に 3 桁の数字。数は 101 から 200 | 拡大。倍率 g は、数を 100 で割った値である |
| `NeovimGuiScale` の後に 3 桁の数字。数は 050 から 099 | 縮小。倍率 g は、数を 100 で割った値である |
| `NeovimGuiScalePad` | 空き |
| それ以外 | なし |

- 拡大と縮小の名前を、倍率の名前と呼ぶ。
- `info` の要素を先頭から見る。倍率の名前が 1 つでもあれば、最初に見つけた倍率の名前で、印と倍率を決める。
- 倍率の名前がなく、`NeovimGuiScalePad` があれば、印は空きになる。
- `NeovimGuiScale049`、`NeovimGuiScale100`、`NeovimGuiScale201`、2 桁と 4 桁の数の名前は、印にしない。
- 倍率が 1 の文字には、印を付けない。印のないセルと同じに描くからである。
- 倍率の上限が 2 なのは、拡大の文字を、文字の行と予約行の 2 行に描くからである。下限の 0.5 は、描き方からは決まらない。
- 要素の `kind` は見ない。プラグインのグループは、`kind` が `syntax` で届く。
- link のグループは、`info` ではリンク先の名前になる。属性のないグループは、`info` に残らない。そのため、印のグループは、自分の属性を 1 つ以上持つ必要がある。
- 印は `HlAttr::scale` に入れる。印のある hl も、属性は今までどおり読んで描く。
- `ext_hlstate` で、nvim は `hl_group_set` も送る。GUI は無視する。

### 拡大の並び (R9.2–R9.4)

GUI は、描く `flush` のたびに、grid 全体から拡大の並びを作る。計算は `crates/core` の `scale::layout` が行う ([core の公開 API](#core-の公開-api))。並びを作るときは、印が縮小のセルを、印のないセルとして扱う。

セルを、次の 2 つに分ける。

- 空きセルは、印が空きで、文字列が空白 1 つのセルである。
- 拡大文字は、印が拡大で、文字列が空でないセルのうち、grid の最後の行にあるか、すぐ下のセルが空きセルか印のないセルであるものである。全角文字の右半分のセルは、文字列が空なので、拡大文字にならない。

折り返した見出しの showbreak と breakindent のセルは、印を持たない。nvim 0.13.0 は、showbreak を `NonText` の hl で、breakindent を hl 0 で描くからである。そのため、これらのセルは印のないセルになり、並びに入らない。

- 2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で確かめた。nvim は `golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、GUI と同じ要求で 25 列 10 行の UI として attach した。
- `showbreak=>` と `breakindent` で、`NeovimGuiScale200` の印を付けた 2 倍の見出しを折り返した。見出しは、extmark の `hl_group` で印を付け、各文字の後ろに `NeovimGuiScalePad` の inline の virt_text を置いた。予約行は `virt_lines_above` で空けた。5 回測り、どれも同じだった。
- markdown-style.nvim 19ecdea の見出しでも、同じ条件で 1 回確かめた。
- どちらでも、showbreak の `>` は `NonText` の hl で、breakindent の空白は hl 0 で届き、印がなかった。
- nvim 0.12.7 は、これらのセルに見出しの印を付けた (issue #149 のコメントでは 4 回)。そのため、前の GUI は、すぐ下のセルと同じ文字列と hl を持つセルを拡大文字から外し、空白だけの並びを並びにしなかった。0.13.0 では、この 2 つの規則が働くセルがないので、規則を除いた。

並びは、grid の最後の行から上へ 1 行ずつ作る。行の中では左から作る。すぐ下の行の並びは、先に決まる。

1. まだ並びに入っていない拡大文字から、並びを始める。その倍率を、並びの倍率とする。
2. 右のセルが、並びと同じ倍率の拡大文字か、空きセルである間、並びを延ばす。全角の拡大文字は、右半分のセルも並びに入る。
3. 並びの文字の行のすぐ下の行が、次の 2 つを満たせば、その行を並びの予約行とする。
	- 並びの列の範囲のどのセルも、ほかの並びに入っておらず、空きセルか印のないセルである。
	- 行のどこかに、空きセルが 1 つ以上ある。
4. grid の最後の行の並びには、予約行がない。予約行がなければ、並びは文字の行の中だけを描く (R9.3)。上の行は使わない。折り返した見出しでは、上の行が前のセグメントの予約行だからである ([D49](decisions.md#d49-大きな見出しはnvim-が空けたセルに-gui-が描く)、[D71](decisions.md#d71-予約行は文字の行の下に置く))。

プラグインは、並びの最初の列 c から、n 列を空ける。n は g × W を四捨五入した数で、W は並びの拡大文字の表示幅の和である。

- 並びのセルの数が n より少ないとき、その並びを、短く切れた並びと呼ぶ。補完のメニューなどの float が、プラグインの空けた空きセルを覆うと、並びは float の前で終わり、短く切れる。
- 短く切れた並びの最後の文字の区間は、並びの最後のセルの右にはみ出す。
- 並びの最後のセルの右隣の列から、列 c + n − 1 までを、並びの足りない列と呼ぶ。grid の右端を超える列は入れない。
- float が見出しの文字を隠すと、見出しは float の前と後ろの 2 つの並びに分かれる。どちらの並びの n も、その並びの文字だけから決まる。float が見出しの初めの文字を隠すときは、後ろの並びだけができる。
- 後ろの並びは、見出しの途中から始まる。このとき、並びのセルの数が n より 1 少なく、見出しの右隣の列が足りない列になることがある。その列のセルは、最後の文字の右端を隠すことがある。
- 前の並びは、短く切れた並びにならないことがある。このとき、最後の文字の区間が float のセルにはみ出せば、float の左端を隠す。たとえば 1.25 倍の見出し `ABC` の `B` を float が覆うと、前の並びは `A` だけで、n = round(1.25 × 1) = 1 はセルの数と同じである。cell_width が 10 なら、`A` の区間は 13 ピクセルなので、float のセルに 3 ピクセルはみ出す。
- 並びの文字の区間は、並びの最後のセルの右端で切らない。通常の見出しの最後の文字も、セルの右にはみ出すからである。1.25 倍の 1 文字の見出しでは、cell_width が 10 なら、3 ピクセルはみ出す。

並びを作ると、各セルの役は次のどれかになる。

| 役 | セル | 描き方 |
|---|---|---|
| 並び | 文字の行の、並びの列の範囲のセル。予約行の、並びの列の範囲の空きセル | 通常の規則では描かない。並びが描く |
| 重ね | 予約行の、並びの列の範囲の、印のないセル。補完のメニューなどである。短く切れた並びの足りない列にある、並びでも空きセルでもないセル。文字の行と、予約行があれば予約行で決める。プラグインが空けた空きセルを覆った float のセルである | 並びの後に、通常の規則で描く。背景色が既定の背景色でも、背景を塗る。メニューは不透明で、下にある並びの文字を隠すからである (R9.4) |
| 通常 | ほかのセル | 今までどおり描く |

並びの文字の位置は、次の式で決める。

- 並びの k 番目の拡大文字の表示幅を w_k とする。k は 1 から数える。全角文字の w_k は 2 である。
- W_k = w_1 + … + w_k とする。W_0 は 0 である。
- 倍率の 100 倍を P とする。`off(W) = floor((P × W × cell_width + 50) / 100)` とする。g × W × cell_width を四捨五入した値である。
- 文字 k の区間は、並びの左端から `off(W_{k−1})` ピクセルの位置から、`off(W_k)` ピクセルの位置までである。並びの左端は、並びの最初のセルの左端である。
- プラグインは、文字 k を、並びの最初の列から `round(g × W_{k−1})` 列目のセルに置く。そのため、文字の区間の左端とセルの左端のずれは、半セル以下である。
- 並びの高さは 2 行である。上端は文字の行の上端で、下端は予約行の下端である。予約行のない並びも、同じ位置に描いてから、文字の行の外を切る。そのため、文字の上の部分だけが見える。

### 並びを描く (R9.2, R9.3, R9.4, R9.6)

並びは、次の規則で描く。

- 各文字の背景色で、文字の区間の 2 行全体を塗る。背景色が既定の背景色なら、塗らない。
- 最後の文字の区間の右端から、並びの最後のセルの右端までは、最後の文字の背景色で塗る。
- 空きセルの背景色は使わない。inline の virt_text の空白は、Visual と検索の色を受けないからである ([D50](decisions.md#d50-倍率の印はext_hlstate-で届くグループの名前で伝える))。文字の背景色が区間を塗るので、Visual と検索の色は文字の間で途切れない (R9.6)。
- 文字の形は、フォントの大きさに g を掛けてラスタライズする。atlas のキーには、倍率も入れる。
- 文字の形は、送り幅の中央が区間の中央に来るように置く。ずれは、[セルの位置](#セルの位置) と同じく丸める。
- baseline は、並びの上端から `round(g × b)` ピクセル下にある。b は、1 倍の行の上端から baseline までのピクセル数である ([セルの位置](#セルの位置))。g 倍にした行を、2 行の上端に揃えて置く形である。g が 2 なら、2 行をちょうど埋める。
- bold、italic、色付きの文字、NFC の正規化、CTLine で並べることは、1 倍の文字と同じ規則である ([書体と装飾](#書体と装飾-r44-r54))。ブロック要素と罫線も、並びの中ではフォントの字形で描く。
- `conceal` の文字は、形を描かない。背景と線は描く。
- 下線、取り消し線、上線は、文字の区間の幅で引く。線の上端は、並びの上端から `round(g × y)` ピクセル下にある。y は、1 倍の行の上端から、1 倍で引く同じ線の上端までのピクセル数である。上線の y は 0 である。太さは 1 倍の太さに g を掛けて丸め、1 ピクセルより細くしない。
- 波線は、文字の区間ごとに、区間の幅の形を描く。周期の数は w_k で、山から谷までの高さは周期の長さの 1/4 である。区間の両端で波の位相が 0 になるので、隣の区間の波とつながる。中央と太さは下線と同じである。atlas のキーは、区間の幅のピクセル数、周期の数、倍率である。
- 予約行のない並びは、背景、文字の形、線を、文字の行の上端と下端で切る。atlas の形は、切った分だけ atlas の矩形も縮める。

フレームのインスタンスは、次の順に並べる。後のインスタンスが前のインスタンスの上に重なる。

1. 通常のセルの背景
2. 通常のセルの [画像の切れ端](#描き方-r107-r108-r1010)
3. 並びの背景
4. 通常のセルの文字
5. 並びの文字
6. 通常のセルと並びの線
7. [並びの上のカーソル](#並びの上のカーソル-r97) の規則で描くカーソルの矩形と、カーソルの中の文字
8. 重ねのセルの背景、画像の切れ端、文字、線
9. ほかのカーソルの矩形と、カーソルの中の文字

画像のセルは、並びに入らない ([画像の印](#画像の印-r105-r106))。そのため、画像の切れ端は、通常のセルか重ねのセルの背景の直後に描く。

重ねのセルは、並びより手前にある。並びの規則で描くカーソルは並びの一部なので、重ねのセルの下に描く。ほかのカーソルは重ねのセルの中にあることがあるので、最後に描く。

並びの最後のセルの右隣のカーソルは、並びの列の範囲の外にかかることがある。2 倍の見出し `AB` の末尾では、カーソルは並びの右隣の列に、2 行の高さで描く。予約行のその列のセルは重ねのセルでないので、カーソルの下になる。insert モードで補完のメニューが下に開くと、メニューの一番上の行は予約行に来る。メニューがカーソルの列にかかれば、GUI はカーソルの下半分をメニューの上に描く。

### 並びの上のカーソル (R9.7)

`Ui::cursor` が次のセルにあるとき、カーソルは並びの規則で描く。

- 並びの拡大文字のセルなら、カーソルの横の範囲は、その文字の区間である。
- 並びの最後のセルの右隣のセルで、文字列が空白 1 つなら、横の範囲は、最後の文字の区間の右端から 1 セルの幅である。insert モードで、見出しの行の末尾にいるときがこれに当たる。
- 並びの最後のセルの右隣のセルでも、文字列が空白 1 つでなければ、カーソルは並びの規則で描かない。そのセルの文字は並びの外にあり、1 倍で描くからである。並びの規則の `Block` は、その文字を覆い、描き直さない。
- 短く切れた並びの最後のセルの右隣のセルでは、文字列が空白 1 つでも、カーソルは並びの規則で描かない。そのセルは足りない列にあるので、重ねのセルである。重ねのセルは、並びの規則で描くカーソルより手前に描くので、そのカーソルを隠す。
- ある並びの拡大文字のセルが、ほかの並びの最後のセルの右隣でもあるときは、拡大文字のセルとして扱う。カーソルは、その文字の上にあるからである。

float が空きセルを覆って並びを短く切ると、並びの最後のセルの右隣は、float の左端のセルである。フォーカスのある float の中で、カーソルがそのセルの空白にあれば、カーソルは float のセルに 1 倍で描く。

float が見出しの途中の文字を隠し、前の並びが短く切れていなければ、前の並びの最後のセルの右隣も、float の左端のセルである ([拡大の並び](#拡大の並び-r92r94))。フォーカスのある float の中で、カーソルがそのセルの空白にあれば、カーソルは並びの規則で描く。GUI は、このセルを見出しの末尾と見分けられない。

- たとえば、列 0 から始まる 1.25 倍の見出し `ABC` は、`A`、`B`、空きセル、`C` の 4 セルである。
- float が `B` と空きセルを覆うと、前の並びは `A` だけで、n = round(1.25 × 1) = 1 はセルの数と同じである。float の左端は列 1 である。
- 列 0 と列 1 は、1.25 倍の 1 文字の見出し `A` の末尾に、insert モードのカーソルがあるときと同じ形である。違うのは、列 1 のセルの hl だけである。
- GUI は `ext_multigrid` を使わず、float を重ねた後の grid を受け取るので、列 1 のセルが float のものだと分からない。
- cell_width が 10 なら、並びの規則で描くカーソルの横の範囲は、grid の左端から 13 から 23 ピクセルである。列 1 のセルは、10 から 20 ピクセルにある。
- float のセルは通常のセルなので、並びの規則で描くカーソルは、その上に重なる。短く切れた並びの右隣と違い、カーソルは隠れない。
- カーソルは、列 1 のセルより 3 ピクセル右にずれる。高さは、予約行を含む 2 行である。

float が見出しの文字を隠すと、後ろの並びが 1 セル短く切れ、見出しの右隣の列が足りない列になることがある ([拡大の並び](#拡大の並び-r92r94))。このときは、insert モードで見出しの末尾にいるカーソルも、1 倍で描く。GUI は、このセルを float のセルと見分けられない。並びの規則で描いても、カーソルは重ねのセルに隠れる。

- たとえば、列 0 から始まる 1.5 倍の見出し `ABCD` は、`A`、空きセル、`B`、`C`、空きセル、`D` の 6 セルである。
- float が初めの 2 セルを覆うと、後ろの並びは `B` から `D` までの 4 セルで、n = round(1.5 × 3) = 5 である。見出しの右隣の列 6 は、足りない列になる。
- cell_width が 10 なら、並びの規則で描くカーソルの横の範囲は、grid の左端から 65 から 75 ピクセルである。列 6 の重ねのセルは、60 から 70 ピクセルにある。
- nvim の既定の insert モードの形は `Vertical(25)` で、幅は 3 ピクセルである。並びの規則で描くと、文字の行では全部隠れ、予約行にだけ出る。1 倍で描けば、カーソルは列 6 のセルの中に全部出る。

カーソルの形ごとに、矩形を次のように決める。

| 形 | 矩形 |
|---|---|
| `Block` | 横の範囲の全体で、並びの 2 行の高さ |
| `Horizontal(n)` | 横の範囲の全体で、高さはセルの高さの n %。並びの下端、つまり予約行の下端に置く |
| `Vertical(n)` | 横の範囲の左端から、幅はセルの幅の n %。並びの 2 行の高さ |

- 幅と高さは、1 ピクセルより細くしない。
- `Block` では、その文字を、カーソルの前景色で、並びの倍率で描き直す。文字の hl が `conceal` のときと、最後のセルの右隣のときは、描き直さない。
- 色は、[カーソル](#カーソル-r45-r412) と同じ規則で決める。
- 予約行のない並びでは、カーソルも文字の行の上端と下端で切る。
- ほかの場所のカーソルは、今までどおり描く。

### 並びの上の preedit (R9.8, R9.9)

カーソルが予約行のある並びの上にあるとき、preedit は並びの倍率 g で描く。ほかのときは、[preedit](#preedit-r43-r48-r49) の規則で 1 倍で描く。

- preedit のセルの並べ方と各文字の幅は、1 倍と同じ規則で決める。preedit の先頭から c セル目の位置を、`at(c) = round(x0 − s + g × c × cell_width)` とする。
- x0 は、最後に描いたフレームのカーソルの横の範囲の、左端のピクセル位置である。
- s は、左にずらすピクセル数である。preedit のセルの数を n とし、`s = min(max(x0 + g × (n + 1) × cell_width − R, 0), x0 − L)` とする。R は grid の右端、L は grid の左端のピクセル位置である。preedit と、末尾のカーソルを置く右隣の 1 セルが、grid の右端に収まるまで左にずらす (R4.3)。
- 文字は、`at(c)` から `at(c + 幅)` の区間に、並びの 2 行の高さで描く。区間は既定の背景色で塗り、文字は既定の前景色で、倍率 g で描く。
- 文字の形の置き方は、並びの文字と同じである。ブロック要素と罫線も、並びと同じく、フォントの字形で描く。
- 区間の右端が grid の右端を超える文字は、描かない。
- 下線は、[並びを描く](#並びを描く-r92-r93-r94-r96) の下線と同じ位置と太さで、既定の前景色で引く。
- 選んだ範囲のセルは、1 倍と同じ規則で決める。その区間は既定の前景色で塗り、文字と下線は既定の背景色で描く。
- 選んだ範囲のセルがなければ、preedit のカーソルを、[並びの上のカーソル](#並びの上のカーソル-r97) と同じ形の規則で、範囲の終わりが指すセルの区間に描く。preedit の末尾なら、右隣の区間に描く。色は、preedit の前景色と背景色を入れ替えたものである。
- 選んだ範囲のセルが 1 つ以上あれば、1 倍の preedit と同じく、preedit のカーソルは描かない。
- 最後に描いたフレームのカーソルは、1 倍の preedit と同じく描かない。
- カーソルの区間の右端が grid の右端を超えるときと、最後に描いたフレームの `Ui::busy` が true のときは、preedit のカーソルを描かない。1 倍の preedit と同じである。

`firstRectForCharacterRange` は、倍率を掛けた矩形を返す (R9.9)。

- preedit を倍率 g で描いているときは、preedit の最初の文字の区間で、並びの 2 行の高さの矩形を返す。
- preedit がなく、カーソルが並びの上にあるときは、カーソルの横の範囲で、並びの 2 行の高さの矩形を返す。
- 矩形の下端は予約行の下端なので、候補ウィンドウは大きな文字の下に出る。

### 小さく描く文字 (R9.11)

印が縮小のセルは、並びを作らない。セルの役は、印のないセルと同じ規則で決める。GUI は、各文字を、その文字のセルの中に小さく描く ([D52](decisions.md#d52-本文より小さい文字はその文字のセルの中に小さく描く))。

- 文字の形は、フォントの大きさに g を掛けてラスタライズする。atlas のキーには、倍率も入れる。
- 文字の形は、送り幅の中央がセルの横幅の中央に来るように置く。全角文字では、2 セル分の横幅の中央に合わせる。ずれは、[セルの位置](#セルの位置) と同じく丸める。
- baseline は、行の上端から `round((1 − g) × cell_height / 2 + g × b)` ピクセル下にある。b は、1 倍の行の上端から baseline までのピクセル数である ([セルの位置](#セルの位置))。g 倍にした行を、セルの高さの中央に置く形である。
- bold、italic、色付きの文字、NFC の正規化、CTLine で並べること、`conceal` は、1 倍の文字と同じ規則である ([書体と装飾](#書体と装飾-r44-r54))。
- ブロック要素と罫線は、1 倍の規則で描く ([ブロック要素](#ブロック要素-r410)、[罫線](#罫線-r411))。隣のセルとつながる形なので、小さくしない。
- 背景、下線、波線、取り消し線、上線は、1 倍のセルと同じ位置と太さで描く。
- カーソルの矩形は、1 倍のセルと同じ規則で描く。`Block` の中の文字は、上の規則の大きさと位置で描き直す。
- preedit は、1 倍の規則で描く ([preedit](#preedit-r43-r48-r49))。

## 画像 (R10)

nvim は、画像に要るセルを grid の中に空けて送る。GUI は、印の付いたセルに、そのセルが受け持つ画像の部分を描く。GUI は配置を決めない。grid の行と列の数も、セルの大きさも変えない ([D55](decisions.md#d55-画像はnvim-が空けたセルに-gui-が描く))。

セルを空けて印を付けるのは、nvim のプラグインである。この節の規則は、プラグインとの約束である。

- GUI は、窓も、スクロールも、markdown も知らない。どのファイルが画像かも知らない。
- 画像のファイルを 1 つだけ開く場合と、markdown の中の画像の違いは、プラグインの中にしかない。
- GUI はプラグインを読み込まない。
- 参照のプラグインは 2 つあり、どちらも GUI とは別の公開リポジトリである。[gitusp/image-preview.nvim](https://github.com/gitusp/image-preview.nvim) は、この約束を扱い、画像のファイルを開いたバッファに画像を置く。[gitusp/markdown-style.nvim](https://github.com/gitusp/markdown-style.nvim) は、markdown の中の画像を見つけ、image-preview.nvim の API で、自分の `virt_lines` に置く。

### 約束を知らせる (R10.1)

GUI は、画像の約束に従うことを、client info の属性でプラグインに知らせる ([D57](decisions.md#d57-セルの大きさはclient-info-の属性で知らせる))。

- `SetClientInfo` は、`attributes` に、キー `neovim_gui_image` と値 `"1"` を入れる ([nvim に送る要求](#nvim-に送る要求-r21))。
- 値は、約束の版である。版 1 は、[画像](#画像-r10) の今の規則である。版を上げる規則は、`neovim_gui_scale` と同じである ([約束を知らせる](#約束を知らせる-r910))。
- プラグインは、`neovim_gui_scale` と同じく、`nvim_list_uis()` の各 UI の `chan` を `nvim_get_chan_info` に渡して、属性を読む。
- `client.attributes.neovim_gui_image` を持つ UI の `chan` を、GUI のチャンネルと呼ぶ。プラグインは、GUI のチャンネルに通知を送る。
- 属性を入れない UI は、画像の印を読まない。

### セルの大きさ (R10.1, R10.2)

プラグインは、画像に空ける列と行の数を、セルの大きさから決める。GUI は、セルの大きさを、client info の属性で知らせる ([D57](decisions.md#d57-セルの大きさはclient-info-の属性で知らせる))。

- `SetClientInfo` は、`attributes` に、キー `neovim_gui_cell_width` と `neovim_gui_cell_height` を入れる。値は、セルの幅と高さのポイント数である。
- ポイント数は、[セルの位置](#セルの位置) の `cell_width` と `cell_height` のピクセル数を、表示倍率で割った値である。
- 値は、ポイント数を 10 進で書いた文字列である。小数部が 0 なら、小数点を書かない。たとえば、14 × 28 ピクセルのセルは、表示倍率 2 で `"7"` と `"14"` になる。幅が 15 ピクセルなら `"7.5"` になる。
- 最初の `SetClientInfo` は、起動時のフォントのセルの大きさを持つ。GUI は、[起動の順序](#起動の順序-r11-r12-r18-r19-r47) の手順 2 で、このセルの大きさから `cols` と `rows` を計算している。
- フォントを読み直したとき (R5.3) と、表示倍率が変わったとき (R5.6) に、どちらかの値が変われば、GUI は `SetClientInfo` を送り直す。
- `TryResize` も送るときは、`SetClientInfo` をその後に送る。プラグインが置き直すとき、nvim の窓の大きさは、新しい grid の大きさになっている。
- どの `SetClientInfo` も、`neovim_gui_scale` を含む 4 つのキーをすべて持つ。nvim は、2 回目の `nvim_set_client_info` で、前の情報をすべて置き換えるからである。nvim 0.12.7 の `:help nvim_set_client_info` は、呼ぶ側が前の情報を合わせて送るように書いている。名前、`version`、チャンネルの種類も、最初と同じである ([D33](decisions.md#d33-gui-のチャンネルの種類は-msgpack-rpc-にする)、[GUI のビルド](#gui-のビルド-r110))。

nvim は、`nvim_set_client_info` を受け取るたびに、`ChanInfo` の autocmd を起こす。

- `v:event.info.id` が GUI のチャンネルなら、プラグインは、すべての画像を置き直す ([置き場所](#置き場所))。
- 置き直すまでは、各画像は、置き場所の幅 × 新しいセルの幅を上限に描かれる ([描き方](#描き方-r107-r108-r1010))。セルが大きくなると、画像も大きくなり、下が切れる。

### 読み込み (R10.3, R10.4, R10.9, R10.11)

プラグインは、画像を置く前に、GUI に画像のファイルを読ませる。プラグインは、GUI のチャンネルに次の 2 つの通知を送る。

| 通知 | Lua | GUI の動作 |
|---|---|---|
| `neovim_gui_image_load` | `vim.rpcnotify(chan, "neovim_gui_image_load", id, path)` | `path` のファイルを読み、`id` の画像として持つ |
| `neovim_gui_image_unload` | `vim.rpcnotify(chan, "neovim_gui_image_unload", id)` | `id` の画像を手放す |

- `id` は、0 から 12543 の整数である。[画像の印](#画像の印-r105-r106) の文字列で表せる範囲である。
- `path` は、ファイルの絶対パスの文字列である。GUI の作業ディレクトリは、nvim の作業ディレクトリと違うからである。
- `id` が範囲の外の通知と、`path` が文字列でない load の通知は、無視する。
- 通知の引数のうち、`id` と `path` より後ろのものは見ない。
- GUI は、この 2 つの通知を `image::notification` で読む。`Ui::handle` は、この通知を扱わない。
- 通知は、届いた順に扱う。redraw の通知との順も変えない。

load を受け取ったら、GUI は次の順に扱う。

1. GUI がその `id` の画像を持つか、読み込み中なら、`ImageFailed` で返事をする。持っている画像も、読み込みも変えない。
2. `path` が絶対パスでなければ、`ImageFailed` で返事をする。
3. それ以外なら、画像のスレッドに渡す。main は、読み終えるのを待たない (R10.11)。
4. 画像のスレッドは、下の規則で読み、テクスチャを作り、main のキューに送る。
5. main は、受け取った画像を `id` の画像として持ち、`ImageLoaded` で返事をする。読めなかったときは、`ImageFailed` で返事をする。

返事は、User autocmd `NeovimGuiImage` である ([nvim に送る要求](#nvim-に送る要求-r21))。

- 読めたときの `data` は `{id = id, width = width, height = height}` である。`width` と `height` は、画像の自然な大きさのポイント数で、小数である。
- 読めなかったときの `data` は `{id = id, error = error}` である。`error` は、人が読むための英語の文字列である。プラグインは、文字列の中身で分岐しない。
- 返事の順は、load の順と同じとは限らない。プラグインは、`data.id` で返事を見分ける。
- GUI は、返事への nvim の返事を使わない。`NeovimGuiImage` の autocmd がなければ、何も起こらない。`NeovimGuiOpen` と同じである ([D42](decisions.md#autocmd-がないとき))。

自然な大きさは、画像のピクセル数を、画像の DPI でポイントに直したものである ([D58](decisions.md#d58-画像は自然な大きさを超えずにmipmap-から描く))。

- 幅は `ピクセルの幅 × 72 / DPI`、高さは `ピクセルの高さ × 72 / DPI` ポイントである。
- DPI は、ImageIO の `kCGImagePropertyDPIWidth` である。縦にも、横の DPI を使う。値がないか、0 以下なら、72 とする。
- ピクセル数は、向きを直した後の、元の画像のピクセル数である。テクスチャを 16384 ピクセルまでに縮めたときも、元のピクセル数を使う。
- たとえば、144 DPI の 560 × 336 ピクセルの画像は、280 × 168 ポイントである。表示倍率 2 では、画像の 1 ピクセルを画面の 1 ピクセルに描く。

画像のスレッドは、次の規則でファイルを読む ([D59](decisions.md#d59-gui-はimageio-が読む画像のファイルだけを読む))。

- `CGImageSourceCreateWithURL` でファイルを開き、`CGImageSourceCreateThumbnailAtIndex` で番号 0 の画像を作る。どの形式も、ファイルの最初の画像だけを読む。アニメーションの GIF は、最初のフレームになる (R10.9)。
- `CGImageSourceCreateThumbnailAtIndex` には、true の `kCGImageSourceCreateThumbnailFromImageAlways` と、16384 の `kCGImageSourceThumbnailMaxPixelSize` を渡す。
- true の `kCGImageSourceCreateThumbnailFromImageAlways` で、ファイルに埋め込まれた小さなサムネイルではなく、元の画像を読む ([D58](decisions.md#実装で確かめたこと))。
- `kCGImageSourceCreateThumbnailWithTransform` は渡さない。ImageIO は、この値で、横と縦の DPI が違う画像の大きさも変えるからである ([D58](decisions.md#実装で確かめたこと))。
- EXIF の向きは、画像のスレッドが、画素を描くときに直す。向きは、ImageIO の `kCGImagePropertyOrientation` の 1 から 8 の値である。値がないか、1 から 8 のどれでもなければ、1 とする。
- 長いほうの辺が 16384 ピクセルより長い画像は、16384 ピクセルまでに縮める。Apple silicon の Metal の 2D テクスチャは、一辺が 16384 ピクセルまでだからである。それより小さい画像は、元の大きさのまま読む。
- ImageIO が読めないファイルは、エラーにする。ファイルがないときと、ImageIO が形式を読めないときである。
- エラーの文を決めるために、画像のスレッドはファイルを `O_NONBLOCK` で開く。開けなければ、OS のエラーの文を返す。開ければ、ImageIO が読めないという文を返す。名前付きパイプも、書き手を待たずにエラーになる ([D59](decisions.md#名前付きパイプ))。
- 形式は、型の一覧で選ばない。`CGImageSourceCreateWithURL` で開けて、`CGImageSourceCreateThumbnailAtIndex` が画像を返したファイルは、すべて読む ([D59](decisions.md#d59-gui-はimageio-が読む画像のファイルだけを読む))。
- PDF は、最初のページを読む。ImageIO は、ページの 1 ポイントを 1 ピクセルにして、不透明な白の上に描く。PDF には DPI の値がないので、自然な大きさは、ページのポイント数になる。
- SVG は、ImageIO が開けないので、エラーになる。
- 画素は、premultiplied alpha の BGRA8 で、sRGB にする。ビューは sRGB で表示するので ([ビューとレイヤー](#ビューとレイヤー-r46-r47-r56))、広い色域の画像の色は、sRGB の範囲に切られる。
- テクスチャは、すべての mip level を持つ。画像のスレッドは、level 0 に画素を入れ、残りの level を GPU で作る。
- 画像のスレッドは、画素を、CoreGraphics が確保した bitmap に描く。`CGBitmapContextCreate` に NULL を渡し、1 行は `幅 × 4` バイトにする。GUI が確保した配列に描くと、手放した後も、同じ大きさのメモリがプロセスに残るからである ([D63](decisions.md#d63-画素を描く-bitmap-はcoregraphics-に確保させる))。
- bitmap には、画像を copy の blend mode で描く。CoreGraphics は、確保した bitmap を 0 で埋めるとは書いていないからである。画像は bitmap の全体を覆うので、どの画素も画像の画素になる。
- GUI は、ネットワークに触れない。パスのファイルだけを読む。

unload を受け取ったら、GUI はその `id` の画像を手放す。

- その `id` を指すセルは、次に描く `flush` から、背景だけを描く ([描き方](#描き方-r107-r108-r1010))。
- 最後に作ったインスタンスの列が使う画像は、次の列を作るまで残す。preedit は、その列に足して描き直すからである ([描画](#描画-r4))。
- 読み込み中の `id` の unload では、GUI は読み終えた画像を捨て、返事をしない。
- GUI が持たず、読み込み中でもない `id` の unload は、無視する。
- unload の後は、同じ `id` をまた load できる。
- GUI は、持つ画像の数も、テクスチャの大きさの合計も制限しない。どの画像をいつ手放すかは、プラグインが決める。16384 × 16384 の画像のテクスチャは、mip level を含めて 1,376 MiB である ([D63](decisions.md#d63-画素を描く-bitmap-はcoregraphics-に確保させる))。

`id` の画像は、load の後は変わらない ([D59](decisions.md#d59-gui-はimageio-が読む画像のファイルだけを読む))。

- ファイルが変わったら、プラグインは、新しい `id` で load する。返事の後にセルを置き直し、古い `id` を unload する。
- GUI は `flush` のときにしか描かない (R2.2)。そのため、使っている `id` の画像を差し替えても、次の `flush` まで画面に出ない。

### 画像の印 (R10.5, R10.6)

GUI は、`hl_attr_define` の `info` にあるグループの名前 `NeovimGuiImage` を、画像の印として読む。読み方は、[倍率の印](#倍率の印-r91) と同じである ([D56](decisions.md#d56-画像の中の位置はセルの文字列で伝える))。

- `info` の要素のどれかの `hi_name` が `NeovimGuiImage` なら、その hl は画像の印を持つ。名前は、全体が一致しなければならない。
- 印は `HlAttr::image` に入れる。印のある hl も、色は今までどおり読む。
- 画像の印のある hl は、倍率の印を持たない。`HlAttr::scale` は `None` である。そのため、画像のセルは、拡大の並びに入らない。
- link のグループと属性のないグループは、`info` に残らない。そのため、`NeovimGuiImage` は、自分の属性を 1 つ以上持つ必要がある。

印の付いたセルを、画像のセルと呼ぶ。画像のセルの文字列は、空白 1 つと、U+0300 から U+036F の結合文字 8 つである。結合文字は、2 つずつで 4 つの数を表す。

| 結合文字 | 数 |
|---|---|
| 1 つ目と 2 つ目 | 画像の `id` |
| 3 つ目と 4 つ目 | 置き場所の中の行 r |
| 5 つ目と 6 つ目 | 置き場所の中の列 c |
| 7 つ目と 8 つ目 | 置き場所の幅 C。単位は列である |

- 各数は、112 進の 2 桁である。上の桁が先に来る。結合文字 U+0300 + d が、桁の値 d を表す。
- 各数の範囲は、0 から 12543 である。12543 は 112 × 112 − 1 である。
- 文字列は 17 バイトである。nvim は 1 つのセルの文字列を 31 バイトまで送るので ([UI の状態](#ui-の状態))、切れずに届く。
- c が C 以上なら、規則に合わない。
- 文字列が規則に合わない画像のセルは、背景だけを描く (R10.10)。

プラグインは、次の Lua で文字列を作る。

```lua
local function digits(v)
	return vim.fn.nr2char(0x300 + math.floor(v / 112)) .. vim.fn.nr2char(0x300 + v % 112)
end
local function cell(id, row, col, cols)
	return " " .. digits(id) .. digits(row) .. digits(col) .. digits(cols)
end
```

### 描き方 (R10.7, R10.8, R10.10)

GUI は、画像のセルごとに、そのセルが受け持つ画像の部分を描く。この部分を、切れ端と呼ぶ。各セルは、自分の文字列の (r, c) と C だけから切れ端を決める。GUI は、置き場所のほかのセルを探さない ([D55](decisions.md#d55-画像はnvim-が空けたセルに-gui-が描く))。

画像を描く大きさは、次のように決める。

- cw と ch は、[セルの位置](#セルの位置) のセルの幅と高さのピクセル数である。
- 自然な幅 N は、[読み込み](#読み込み-r103-r104-r109-r1011) の自然な幅のポイント数に、表示倍率を掛けたピクセル数である。
- 描く幅 D は、`min(C × cw, N)` ピクセルである。画像は、自然な大きさより大きく描かない ([D58](decisions.md#d58-画像は自然な大きさを超えずにmipmap-から描く))。
- 描く高さは、`D × 画像の高さ / 画像の幅` ピクセルである。縦横の比は変えない。
- 画像の左上は、置き場所の左上である。置き場所の左上は、置き場所の行 0、列 0 のセルの左上である。

セル (r, c) の切れ端は、描いた画像のうち、x が `[c × cw, (c + 1) × cw)`、y が `[r × ch, (r + 1) × ch)` の部分である。x と y は、描いた画像の左上からのピクセル数である。

- 切れ端は、セルの矩形の中の、同じ位置に描く。
- 描いた画像の外にあるセルの部分は、背景だけになる。C × cw が D より大きいとき、最後の列のセルの右に、この部分が残る。
- 置き場所の一部が、窓の端、float、fold で見えなくても、見えるセルは自分の切れ端を描く。
- セルの背景は、いつもどおり描く。切れ端は、その上に alpha で重ねる。下の色とは、文字の形と同じく sRGB の値で重ねる。
- 画像のセルの文字と線は、描かない。カーソルの `Block` の中でも、文字を描き直さない。
- 次のセルは、背景だけを描く (R10.10)。文字列が規則に合わないセル、GUI がその `id` の画像を持たないセル、セルの全体が描いた画像の外にあるセルである。

切れ端は、テクスチャを次のように読む。

- mip level の中も、level の間も、線形に補間する。Metal の sampler では、`min_filter`、`mag_filter`、`mip_filter` がどれも `linear` である。縮めて描いた文字も読めるようにするためである (R10.8、[D58](decisions.md#mipmap))。
- テクスチャの端では、`clamp_to_edge` にする。
- 切れ端のインスタンスの順は、[描画](#描画-r4) と [並びを描く](#並びを描く-r92-r93-r94-r96) にある。

### 置き場所

プラグインは、画像を、幅 C 列、高さ R 行のセルの矩形に置く。この矩形を、置き場所と呼ぶ。

1. GUI のチャンネルがなければ、プラグインは何もしない。
2. プラグインは、画像を load し、`NeovimGuiImage` の返事を待つ。返事の前には、セルを置かない。そのため、画像のないまま画像のセルを描くフレームはない。
3. C を選ぶ。
4. C と、返事の `width` と `height` と、属性の `neovim_gui_cell_width` と `neovim_gui_cell_height` から、R を決める。
5. 置き場所の各行を、`virt_lines` の 1 行にする。行 r は、c が 0 から C − 1 のセルの文字列をつなげた 1 つの chunk で、hl は `NeovimGuiImage` である。

C は、1 から 12543 の整数なら、どの値でもよい。C の選び方は約束に入らず、プラグインが決める ([D60](decisions.md#d60-置き場所の幅はプラグインが選ぶ))。

- GUI は、描く幅を C から決める ([描き方](#描き方-r107-r108-r1010))。C を減らせば、画像は縦横の比を保ったまま小さく描かれる。
- C × cell_width が画像の自然な幅より広ければ、置き場所の右に、背景だけの部分が残る。
- 参照のプラグインは、窓の文字の幅と高さに収まるように C を選ぶ。その式と根拠は、image-preview.nvim の [design.md の置き場所](https://github.com/gitusp/image-preview.nvim/blob/main/docs/design.md#置き場所) にある。markdown の画像では、収める高さを markdown-style.nvim が決める。その規則は、markdown-style.nvim の [design.md の画像](https://github.com/gitusp/markdown-style.nvim/blob/main/docs/design.md#画像) にある。

R は、次の式で決める。単位はポイントである。

```
drawn = min(C × cell_width, width)
R = ceil(drawn × height / width / cell_height)
```

- drawn は、GUI が描く幅をポイントで表したものである。GUI は、同じ値をピクセルで計算する ([描き方](#描き方-r107-r108-r1010))。
- R が式より小さいと、画像の下が切れる。

プラグインは、次の規則も守る。

- 窓ごとに違う C を選ぶなら、窓ごとに namespace を分ける。窓に限らない `virt_lines` は、同じバッファのすべての窓に出る。`vim.api.nvim__ns_set(ns, {wins = {win}})` で、namespace を窓 `win` に限る。
- `virt_lines_overflow` は、`"trunc"` か `"scroll"` にする。`"scroll"` の置き場所は、横にスクロールすると左が切れる。各セルが自分の位置を持つので、GUI は見えるセルの切れ端を描く。
- `virt_lines_overflow` を `"wrap"` と `"auto"` にしない。nvim 0.13.0 は、`"wrap"` の virt_lines を、窓の幅で次の行に折り返す。`"auto"` は、`wrap` の窓で同じく折り返す。折り返した部分のセルも自分の位置の切れ端を描くので、その切れ端は次の行の左に並び、画像が裂ける (推論)。
	- 2026-12-11 に、Homebrew の nvim 0.13.0 を `golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、20 列 6 行の UI として attach した。
	- 30 文字の virt_lines を、`wrap` と `nowrap` の窓に置いた。各組み合わせを 3 回測り、どれも同じだった。
	- `"wrap"` は、残りの 10 文字を次の行に描いた。`"auto"` は、`wrap` の窓でだけ同じく描いた。`"trunc"` と `"scroll"` は、20 文字で切った。
	- nvim 0.12.7 は、`"wrap"` を引数の誤りとして拒んだ (issue #149 のコメント)。0.13.0 の news は、`"wrap"` と `"auto"` を新しい値として挙げる。参照のプラグインは、どちらも `virt_lines_overflow` を指定せず、既定の `"trunc"` を使う。
- `NeovimGuiImage` のグループに、自分の属性を 1 つ以上付ける ([画像の印](#画像の印-r105-r106))。
- GUI のチャンネルの `ChanInfo` が起きたら、すべての画像の置き場所を決め直し、置き直す ([セルの大きさ](#セルの大きさ-r101-r102))。セルの大きさが変わると、同じ C でも R が変わる。
- `id` は、GUI が持つ画像と読み込み中の画像のどれとも重ならないように選ぶ。
- 画像を使わなくなったら、セルを消してから unload する。
- 画像のファイルを 1 つだけ開く場合も、markdown の中の画像も、同じ規則で置く。違うのは、どの行に置くかだけである。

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
- 起動の `UiAttach`、ウィンドウとフォントから計算した大きさが変わったときの `TryResize`、`Input`、`Mouse`、`Drop`、`SetFocus(true)` のうち、最後に送ったものの後に、まだ送り直していない。

GUI は、送り直すかどうかを、その `flush` を描くかどうかより先に決める。手元に後の `flush` があって描かない `flush` でも、送り直すかどうかを決める ([スレッド](#スレッド-r25-r26))。送り直した後は、大きさが一致せず、返事も届いていないので、[描く flush](#描く-flush-r47) の規則でその `flush` を描かない。nvim が送り直した大きさに戻すまで、nvim が変えた大きさの grid は描かない。

- `TryResize` で送った大きさを nvim が受け付けなかったときは、送り直さない。nvim は受け付けなかった大きさを返事より前の `flush` で伝えるので、返事の後の `flush` では大きさが変わっていない ([D15](decisions.md#d15-nvim-が決めた大きさでも描く))。
- `UiAttach` の返事は、`grid_resize` より先に届く。attach で送った大きさを nvim が受け付けなかったときは、最初の `flush` で 1 回だけ送り直す。
- modeline のあるファイルを起動時に開くと、nvim は最初の `flush` で modeline の大きさを伝える。このときも送り直す。
- `VimResized` の autocmd が `vim.schedule` などで後から `columns` か `lines` を変えると、nvim は送り直した大きさをすぐに打ち消す。この送り合いは、`Input`、`Mouse`、`Drop` なしで続く。GUI は 1 回送り直したら送らなくなるので、送り合いは止まる。grid は nvim が変えた大きさのまま残る。
- 人が打ったコマンドで nvim が大きさを変えたときは、何回目でも送り直す。コマンドのキーを `Input` で送ったので、まだ送り直していないからである。modeline のあるファイルで `:e!` を何回打っても、grid はそのたびにウィンドウの大きさに戻る。
- `Mouse` と `Drop` も、`Input` と同じく人の操作として扱う。マウスの操作や、ドロップで開いたファイルの modeline で nvim が大きさを変えたときも、何回目でも送り直す。`Mouse` には `Move` も含む ([D68](decisions.md#大きさを送り直す回数))。
- ほかのツールが modeline のあるファイルを書き換えると、ウィンドウがフォーカスを得たときに、nvim がファイルを読み直して大きさを変えることがある。GUI は、この大きさも何回目でも送り直す。`SetFocus(true)` を送ったので、まだ送り直していないからである ([D30](decisions.md#フォーカスで数え直す))。
- 上の autocmd を入れたまま、人が大きさを変えるコマンドを打つと、GUI はまた 1 回送り直してから止まる。
- `Input` も `Mouse` も `Drop` も、ウィンドウの大きさの変化もフォーカスの変化もないまま、nvim が大きさを 2 回変えると、2 回目の大きさは戻さない。たとえば、modeline のあるファイルを起動時に開き、timer で `:e!` を実行すると、`:e!` の大きさは残る。GUI は、この変化と上の autocmd の送り合いを見分けられない ([D30](decisions.md#送り直すのは-1-回にする))。
- nvim 0.13.0 は、`autoread` のバッファのファイルを見張り、ほかのツールが書き換えてから約 0.1 秒で読み直す。フォーカスは待たない。人が何も打たず、フォーカスも移さない間に 2 回書き換えられると、2 回目の大きさは戻さない ([D30](decisions.md#ファイルの監視で読み直す)、[送り直すのは 1 回にする](decisions.md#送り直すのは-1-回にする))。
- 戻さなかった大きさは、後で `Input` か `SetFocus(true)` を送っても残る。GUI は、大きさが前の `flush` から変わったときにだけ送り直すからである。
- ウィンドウかフォントで大きさが変わると、GUI は新しい大きさを送る。その後に nvim が大きさを変えれば、また 1 回送り直す。戻さなかった大きさも、ここで戻る。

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
- ウィンドウが key になったら `SetFocus(true)` を、key でなくなったら `SetFocus(false)` を送る (R6.2)。`SetFocus(true)` を送った後に nvim が大きさを変えれば、[nvim が変えた大きさを戻す](#nvim-が変えた大きさを戻す-r65) で、また 1 回送り直す。
- 起動時に、`ApplePressAndHoldEnabled = NO` を `NSUserDefaults` の `registerDefaults` でアプリの既定値として登録する (R1.6)。

### .app (R1.5, R1.10)

`.app` は `tools/bundle.py` で作る。`golden.py` と同じく、Python の標準ライブラリだけを使う。

```sh
python3 tools/bundle.py
```

- 最初に、リポジトリのルートで `git describe --always --dirty` を実行する。出力の前後の空白を除いた文字列を、`.app` を作ったコミットとする。たとえば、`34f193e`、`34f193e-dirty`、タグを作った後の `v0.1.0-3-g34f193e` である。
- git が失敗したら、`.app` に触れずに終了コード 1 で終わる。理由は、git が標準エラーに書く。
- 次に、`cargo build --release -p neovim-gui --message-format=json-render-diagnostics` を実行する。cargo には、`bundle.py` が受け取った環境変数に、`NEOVIM_GUI_COMMIT` を足して渡す。値は、`.app` を作ったコミットである ([GUI のビルド](#gui-のビルド-r110))。ビルドが失敗したら、`.app` に触れずに終了コード 1 で終わる。
- `NEOVIM_GUI_COMMIT` の値が前のビルドと違えば、cargo は `crates/app` をコンパイルし直す。
- 包む実行ファイルのパスは、cargo が標準出力に書く `compiler-artifact` の `executable` から読む。`target/release` を決め打ちすると、`CARGO_TARGET_DIR` や `build.target` で出力先が変わったときに、古い実行ファイルを包んでしまう。
- `.app` は、実行ファイルと同じディレクトリに `neovim-gui.app` として作る。既定の出力先では `target/release/neovim-gui.app` になる。
- `build.target` に複数のターゲットを書くと、cargo はターゲットごとに実行ファイルを作る。`.app` も、それぞれの実行ファイルの隣に 1 つずつ作る。
- 実行ファイルは `neovim-gui.app/Contents/MacOS/neovim-gui` に写す。
- `.app` を 1 つ作り終えるごとに、そのパスを 1 行で標準出力に書く。
- `Contents/Info.plist` の `CFBundleIdentifier` は `io.github.gitusp.neovim-gui`、`CFBundleExecutable` は `neovim-gui`、`CFBundlePackageType` は `APPL` である。`NSHighResolutionCapable` は true にする。
- `CFBundleShortVersionString` は、`.app` を作ったコミットにする。Finder の「情報を見る」に出る。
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

- `.app` は、`public.data` のファイルを開けると宣言する ([.app](#app-r15-r110))。`.rs`、`.lua`、`.vim`、`.gitignore` などのテキストのファイルは、`public.text` に含まれず、`public.data` にだけ含まれるからである。そのため、画像や PDF の「このアプリケーションで開く」にも GUI が出る。
- `LSHandlerRank` は `Alternate` にする。GUI は、ほかのアプリから既定を奪わない。GUI を既定にするかどうかは、使う人が Finder の「情報を見る」で決める。
- ディレクトリは宣言しない。ディレクトリは `public.folder` で、`public.data` に含まれない。
- `application:openURLs:` は、届いた URL のうちファイルの URL から、`path` を届いた順に集める。ファイルの URL でないものは捨てる。集めたパスが 1 つ以上あれば、`Open(paths)` を 1 回送る。1 回の呼び出しで届いた複数のファイルは、1 つの `Open` になる。
- GUI は `Open` の返事を使わない。
- `Open` は、`crates/core/src/open.lua` を `nvim_exec_lua` で実行する。Lua は、pattern の `NeovimGuiOpen` と、パスの文字列の配列を、引数で受け取る。パスは msgpack の文字列のまま届くので、shell にも Vim のコマンド行にも入らない ([D39](decisions.md#d39-fish-でも引数を変えずに渡す))。
- `open.lua` は、`nvim_exec_autocmds("User", {pattern = pattern, data = {paths = paths}, modeline = false})` を実行する (R8.2, R8.5)。`vim.v.vim_did_enter` が 1 なら、すぐに実行する。0 なら、`once` の `VimEnter` の autocmd を作り、その中で実行する。nvim は、attach の後に届いた要求を、init.lua が autocmd を定義する前に実行することがある。`VimEnter` は、init.lua と `-c` の後に来る ([D42](decisions.md#initlua-より先に届く要求))。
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

### ドロップ (R8.5–R8.7)

ウィンドウへのドロップは、Apple Event ではなく、ビューがドラッグ アンド ドロップの受け先になる仕組み (`NSDraggingDestination`) で届く。GUI はファイルを開かず、パスも貼らない。GUI はパスを User autocmd `NeovimGuiDrop` に渡し、ファイルを開くか、パスを貼るかは、init.lua が決める ([D67](decisions.md#d67-ドロップしたファイルは別の-user-autocmd-で-nvim-に渡す))。

- ビューは、`registerForDraggedTypes:` で `NSPasteboardTypeFileURL` を登録する。
- GUI は、ファイルの URL を、pasteboard の `readObjectsForClasses:options:` に `NSURL` と `NSPasteboardURLReadingFileURLsOnlyKey` を渡して読む。
- AppKit は、登録した型を pasteboard が持つドラッグだけを、ビューに届ける。`draggingEntered:` は、いつも `NSDragOperationCopy` を返す (R8.6)。
- ビューは、`draggingUpdated:` を持たない。AppKit は、ドラッグがビューの上にある間、`draggingEntered:` の値を使う ([D67](decisions.md#ドラッグの間に返す値))。
- ディレクトリも受け付ける。Finder から開くときと違い、ドロップのディレクトリは、宣言しなくても届く。
- ファイルの URL を持たないドラッグ アンド ドロップは受け付けない。文字列、Web の URL、ファイルの約束 (`NSFilePromiseReceiver`) がこれに当たる。AppKit は、これらのドラッグをビューに届けない。ファイルの約束を受け取るには、GUI がファイルを書くディレクトリを決めることになる ([D67](decisions.md#ファイルの-url-を持たないドラッグ))。
- `performDragOperation:` は、ファイルの URL の `path` を、pasteboard の順に集める。`Drop(paths)` を 1 回送り、YES を返す。1 回のドロップの複数のファイルは、1 つの `Drop` になる。ファイルの URL を 1 つも読めなければ、何も送らずに NO を返す。
- `Drop` を送った後、GUI は、`NSApplication` の `activate` でアプリを前面に出し、`makeKeyAndOrderFront:` でウィンドウを key にする (R8.7)。前面に出せば、ドロップの直後にキーを打てる。`activate` で前面に出るかは、まだ実機で確かめていない ([D67](decisions.md#前面に出す))。
- `run_inactive` で動かすときも、同じく呼ぶ。`run_inactive` のアプリは、activation policy が `Prohibited` なので、macOS が前面に出さない ([testing.md の AppKit テスト](testing.md#cratesapp-の-appkit-テスト))。
- GUI は、ドロップの位置を nvim に渡さない。ドロップでは、nvim のカーソルも動かさない。
- ドロップは、`Ui::mouse` に関係なく受け付ける。nvim のマウスの操作ではなく、ファイルを渡す操作だからである。
- `Drop` は、`Open` と同じ `open.lua` を、pattern を `NeovimGuiDrop` にして実行する。`VimEnter` を待つ規則も同じである。
- `NeovimGuiDrop` の autocmd がなければ、何も起こらない (R8.4)。
- init.lua の例を示す。terminal モードではパスを貼り、ほかのモードでは新しいタブで開く。`shellescape` は、空白と `'` を含むパスを、shell の 1 つの引数として貼るために使う。terminal モードの `nvim_paste` は、パスを `:terminal` のジョブに送る。ジョブが bracketed paste を有効にしていれば、nvim はパスを bracketed paste で囲む ([D67](decisions.md#terminal-モードで貼る))。

```lua
vim.api.nvim_create_autocmd("User", {
	pattern = "NeovimGuiDrop",
	nested = true,
	callback = function(ev)
		if vim.api.nvim_get_mode().mode == "t" then
			local quoted = vim.tbl_map(vim.fn.shellescape, ev.data.paths)
			vim.api.nvim_paste(table.concat(quoted, " "), false, -1)
			return
		end
		for _, path in ipairs(ev.data.paths) do
			vim.cmd("tabedit " .. vim.fn.fnameescape(path))
		end
	end,
})
```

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
		Array(Vec<Value>),
		Map(Vec<(Value, Value)>),
	}
	pub fn encode_value(value: &Value) -> Vec<u8>;
	#[derive(Clone, Copy)]
	pub struct ValueRef<'a>;
	impl<'a> ValueRef<'a> {
		pub fn as_int<T: TryFrom<i64>>(self) -> Option<T>;
		pub fn as_bool(self) -> Option<bool>;
		pub fn as_str(self) -> Option<Cow<'a, str>>;
		pub fn items(self) -> Option<Items<'a>>;
		pub fn entries(self) -> Option<Entries<'a>>;
	}
	pub struct Items<'a>;
	impl<'a> Iterator for Items<'a> {
		type Item = ValueRef<'a>;
	}
	pub struct Entries<'a>;
	impl<'a> Iterator for Entries<'a> {
		type Item = (ValueRef<'a>, ValueRef<'a>);
	}
	pub enum Message<'a> {
		Request { id: u32, method: Cow<'a, str>, params: ValueRef<'a> },
		Response { id: u32, result: ValueRef<'a> },
		Notification { method: Cow<'a, str>, params: ValueRef<'a> },
	}
	pub struct Decoder;
	impl Decoder {
		pub fn new() -> Decoder;
		pub fn push(&mut self, bytes: Vec<u8>);
		pub fn messages(&self) -> impl DoubleEndedIterator<Item = Message<'_>> + ExactSizeIterator;
		pub fn release(&mut self, n: usize);
	}
	pub enum Request {
		SetClientInfo { cell_width: f64, cell_height: f64, commit: Option<&'static str> },
		UiAttach { cols: u16, rows: u16 },
		GetApiInfo,
		InstallCmdtypeHook { channel: i64 },
		TryResize { cols: u16, rows: u16 },
		Input(String),
		Command(String),
		SetFocus(bool),
		Open(Vec<String>),
		Drop(Vec<String>),
		Mouse { event: mouse::Event, mods: keys::Mods, row: u16, col: u16 },
		ImageLoaded { id: u16, width: f64, height: f64 },
		ImageFailed { id: u16, error: String },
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
		pub scale: Scale,
		pub image: bool,
		pub url: Option<String>,
	}
	pub enum Scale {
		None,
		Enlarge(u16),
		Shrink(u16),
		Pad,
	}
	pub fn flushes(msg: &rpc::Message<'_>) -> bool;
	impl Ui {
		pub fn new() -> Ui;
		pub fn handle(&mut self, msg: &rpc::Message<'_>) -> bool;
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
		pub fn mouse(&self) -> bool;
		pub fn mousemoveevent(&self) -> bool;
		pub fn reply(&self, id: u32, method: &str, params: rpc::ValueRef<'_>) -> Vec<u8>;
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
		Preedit { text: String, selected_utf16: std::ops::Range<usize> },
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

pub mod scale {
	pub struct Layout {
		pub runs: Vec<Run>,
		pub cursor: Option<CursorSpan>,
	}
	pub struct Run {
		pub row: u16,
		pub col: u16,
		pub end: u16,
		pub percent: u16,
		pub reserved: bool,
		pub chars: Vec<RunChar>,
	}
	pub struct RunChar {
		pub col: u16,
		pub width: u16,
		pub left: u32,
		pub right: u32,
	}
	pub struct CursorSpan {
		pub run: usize,
		pub char: Option<usize>,
		pub left: u32,
		pub right: u32,
	}
	pub enum Role { Plain, Run, Over }
	pub fn layout(ui: &ui::Ui, cell_width: u32) -> Layout;
	impl Layout {
		pub fn role(&self, row: u16, col: u16) -> Role;
	}
}

pub mod image {
	pub enum Notification {
		Load { id: u16, path: String },
		Unload { id: u16 },
	}
	pub fn notification(msg: &rpc::Message<'_>) -> Option<Notification>;
	pub struct Piece {
		pub id: u16,
		pub row: u16,
		pub col: u16,
		pub cols: u16,
	}
	pub fn piece(text: &str) -> Option<Piece>;
}

pub mod mouse {
	pub enum Button { Left, Right, Middle, X1, X2 }
	pub enum Wheel { Up, Down, Left, Right }
	pub enum Event {
		Press(Button),
		Drag(Button),
		Release(Button),
		Wheel(Wheel),
		Move,
	}
	pub fn cell(layout: &scale::Layout, size: (u16, u16), cell: (u32, u32), x: i64, y: i64) -> (u16, u16);
	pub struct Pointer;
	impl Pointer {
		pub fn new() -> Pointer;
		pub fn sends(&mut self, event: Event, mouse: bool, mousemoveevent: bool) -> bool;
	}
	pub struct Scroll;
	impl Scroll {
		pub fn new() -> Scroll;
		pub fn wheel(&mut self, dx: f64, dy: f64, precise: bool, began: bool) -> Option<(Wheel, u32)>;
	}
}
```

- `Value` は、GUI が書く値である。`rpc::encode_value` は、`rpc::encode` と同じ規則で、各値を最も短い形で書く。`Value::Float` は、いつも float 64 の形で書く。テストは、これで nvim が送るバイト列を作る。
- `Decoder` は、`push` されたバイト列を、`release` されるまで持つ。
- `Decoder::messages` は、完成したメッセージのうち、`release` されていないものを届いた順に返す。バイト列がどこで切れて届いても、同じメッセージを返す。
- `Decoder::release(n)` は、`messages` が返す先頭の `n` 個を手放す。呼ぶ側は、`messages` が返す数より大きい `n` を渡さない。
- `ValueRef` は、`Decoder` が持つバイト列の中の 1 つの値を指す。`as_int` などを呼んだときに、その場で読む。heap に値を作らない。
- `ValueRef::as_str` は、UTF-8 として読めないバイトを U+FFFD に置き換える。読めるときは、バイト列を借りて返す。`Message` の `method` も同じである。
- `Message::Response` は、返事の `error` を持たない。GUI は、返事の `error` を読まないからである。
- `ValueRef::as_int` は、i64 に収まり、`T` にも収まる整数だけを返す。nvim の API の Integer は符号つきの 64 ビットなので、nvim は i64 に収まらない uint64 を送らない。`as_int` は、この値を確かめずに、uint64 の 64 ビットをそのまま i64 として読む。
- `ValueRef::items` は配列の要素を、`ValueRef::entries` は map のキーと値の組を、前から順に返す。次へ進むときは、今の要素を読み飛ばす。そのため、配列の後ろの要素ほど、取り出すのに時間がかかる。
- `rpc::encode_error` は、msgid が `id` の要求へのエラーの返事 `[1, id, message, nil]` を作る。
- `Request::SetClientInfo` の `cell_width` と `cell_height` は、[セルの大きさ](#セルの大きさ-r101-r102) のポイント数である。`rpc::encode` は、各値を Rust の `f64` の `Display` で文字列にする。`7.0` は `"7"`、`7.5` は `"7.5"` になる。
- `Request::SetClientInfo` の `commit` は、GUI を作ったコミットである ([GUI のビルド](#gui-のビルド-r110))。`rpc::encode` は、`Some(c)` なら `version` を `{commit = c}` に、`None` なら `{}` にする。
- `Request::ImageLoaded` の `width` と `height` は、画像の自然な大きさのポイント数である ([読み込み](#読み込み-r103-r104-r109-r1011))。
- `Request::Drop` は、`Request::Open` と同じ `open.lua` を送る。違うのは、Lua に渡す pattern だけである。
- `rpc::encode` は、`Request::Mouse` の `event` を、次の表で `nvim_input_mouse` の `button` と `action` にする。`Button` の名前は、`"left"`、`"right"`、`"middle"`、`"x1"`、`"x2"` である。

| `Event` | `button` | `action` |
|---|---|---|
| `Press(b)` | `b` の名前 | `"press"` |
| `Drag(b)` | `b` の名前 | `"drag"` |
| `Release(b)` | `b` の名前 | `"release"` |
| `Wheel(w)` | `"wheel"` | `"up"`、`"down"`、`"left"`、`"right"` |
| `Move` | `"move"` | `""` |

- `Request::Mouse` の `modifier` は、`mods` を [修飾キー](#修飾キー-r116) の規則でつなげた文字列である。
- `Ui::handle` は、redraw と `neovim_gui_cmdtype` の通知だけを扱い、ほかのメッセージは無視する。
- `Ui::handle` は、`flush` を含む redraw の通知を適用したときに true を返し、それ以外では false を返す。nvim は `flush` を通知の最後に置くので、true が返ったときの状態は `flush` の時点の状態である ([D13](decisions.md#d13-flush-は-redraw-の通知の最後に来る))。
- `ui::flushes` は、`Ui::handle` が同じメッセージに返す値を、状態を変えずに返す。main は、これで手元の最後の `flush` を探す ([スレッド](#スレッド-r25-r26))。
- `Ui::size` は `(cols, rows)` を返す。
- `Ui::cell` は、全角文字の右半分に空文字列を返す。
- `Ui::hl` は、そのセルの `hl_attr_define` の内容を返す。色が指定されていなければ `None` になる。
- `HlAttr` の真偽値は、`rgb_attr` にキーがなければ false である。`blend` は、キーがなければ 0 である。nvim は `blend` を 0 から 100 の整数で送る。
- `HlAttr::scale` は、`info` から読んだ [倍率の印](#倍率の印-r91) である。`Enlarge` と `Shrink` の値は、倍率の 100 倍である。`Enlarge` は 101 から 200、`Shrink` は 50 から 99 である。印がなければ `None` である。
- `HlAttr::image` は、`info` から読んだ [画像の印](#画像の印-r105-r106) である。true なら、`HlAttr::scale` は `None` である。
- `HlAttr::url` は、`rgb_attr` の `url` の文字列である。キーがなければ `None` である。GUI は、`url` を描かず、[リンク](#リンク-r119) の `neovim_gui_url` への返事にだけ使う。
- `underdouble`、`underdotted`、`underdashed` は、`underline` として読む。nvim の TUI も、下線の種類を受け付けない terminal では、普通の下線で描かせる ([D43](decisions.md#下線の種類))。
- `standout` は、`reverse` として読む。nvim の TUI が使う Ghostty と xterm の terminfo は、`standout` を `reverse` と同じ SGR 7 にする ([D43](decisions.md#standout))。
- `Ui::cursor` と `Ui::cell` の行と列は 0 から数える。
- `Input::new` のモードは `normal`、cmdline の種類は空文字列である。
- `Ui::cmdtype` は、最後に届いた `neovim_gui_cmdtype` の値を返す。まだ届いていなければ空文字列を返す。
- `Ui::cursor_shape` は、`mode_idx` で `mode_info` を引いた要素の形を返す。`mode_info_set` がまだ届いていないとき、`cursor_style_enabled` が false のとき、`mode_idx` が表の外のときは `Block` を返す。
- `Ui::cursor_hl` は、カーソルの `attr_id` の hl の内容を返す。`attr_id` が 0 のときと、`Ui::cursor_shape` が上の理由で `Block` を返すときは `None` を返す。
- `Ui::busy` は、`busy_start` の後は true、`busy_stop` の後は false を返す。初めは false である。
- `Ui::mouse` は、`mouse_on` の後は true、`mouse_off` の後は false を返す。初めは false である。
- `Ui::mousemoveevent` は、`option_set` で最後に届いた `mousemoveevent` の値を返す。初めは false である。
- `Ui::reply` は、msgid が `id` の要求への返事のバイト列を作る。`method` が `neovim_gui_url` なら、[リンク](#リンク-r119) の規則で返事をする。ほかの `method` には、`rpc::encode_error` で `neovim-gui does not handle requests` のエラーを返す。
- `Input::key_down` は、経路が生なら `Done` に送る文字列を入れて返す。経路が IME なら `AskIme` を返す。preedit がないときの `<Esc>` は、ルート表で IME でも生として扱う (R3.14)。呼び出し側は `interpretKeyEvents` を呼び、届いた callback を `insert_text` などに渡し、最後に `finish_ime` を呼ぶ。
- `Input::do_command` は selector を受け取らない。どの selector でも、`finish_ime` が元のキーを生のキーとして送る (R3.7)。
- `Effect::Preedit` の `selected_utf16` は、IME が preedit の中で選んだ範囲である。`text` の UTF-16 単位で数える。`start` は `end` 以下で、`end` は `text` の UTF-16 の長さ以下である。長さが 0 の範囲は、IME のカーソルの位置を表す。
- `Effect` の並びは、起きた順にする。preedit を消してから文字列を送る場合は、`ClearPreeditAtFlush` が `Send` より前に来る。`set_mode` と `set_cmdtype` で preedit を破棄する場合は、`DiscardMarkedText` が `ClearPreeditAtFlush` より前に来る。経路が IME のまま変わる場合は、preedit を残す。
- `set_mode` と `set_cmdtype` が返す効果は、`DiscardMarkedText` と `ClearPreeditAtFlush` だけである。どちらも描き直さないので、main がブロックの中で描くのは、手元の最後の `flush` のときだけになる ([D36](decisions.md#d36-経路の変化で破棄した-preedit-は次の-flush-まで描く))。
- `scale::layout` は、`ui` の grid 全体から、[拡大の並び](#拡大の並び-r92r94) の規則で並びを作る。`Shrink` のセルは、`None` のセルと同じに扱う。`cell_width` は、[セルの位置](#セルの位置) のセルの幅のピクセル数である。AppKit、Metal、CoreText を使わないので、ゴールデンテストで確かめられる。
- `Layout::runs` は、行の順、行の中では左からの順に並ぶ。並びを作る順とは違う。
- `Run::row` は文字の行である。`Run::col` は並びの最初の列で、`Run::end` は並びの最後の列の次の列である。
- `Run::percent` は、並びの倍率の 100 倍で、101 から 200 である。
- `Run::reserved` は、文字の行のすぐ下の行が予約行なら true である。false の並びは、文字の行の中だけを描く。
- `RunChar` は、並びの拡大文字を左から並べる。`col` は grid の列、`width` は表示幅の 1 か 2 である。
- `RunChar::left` と `RunChar::right` は、文字の区間の両端である。並びの左端からのピクセル数で、`off(W_{k−1})` と `off(W_k)` である。
- `Layout::cursor` は、`Ui::cursor` が並びの拡大文字のセルか、並びの最後のセルの右隣の、文字列が空白 1 つのセルにあるときに、カーソルの横の範囲を持つ。右隣のセルが空白でなければ、`None` である。短く切れた並びの右隣のセルでも、`None` である。`run` は `runs` の番号である。`char` は `chars` の番号で、右隣のときは `None` である。`left` と `right` は、並びの左端からのピクセル数である。拡大文字のセルが、ほかの並びの最後のセルの右隣でもあるときは、拡大文字のセルとして扱う ([並びの上のカーソル](#並びの上のカーソル-r97))。
- `Layout::role` は、セルの役を返す。`Run` は並び、`Over` は重ね、`Plain` は通常である。grid の外のセルには `Plain` を返す。
- `image::notification` は、`neovim_gui_image_load` と `neovim_gui_image_unload` の通知を読む ([読み込み](#読み込み-r103-r104-r109-r1011))。ほかのメッセージと、規則に合わない通知には `None` を返す。`path` が絶対パスかどうかは見ない。
- `image::piece` は、[画像の印](#画像の印-r105-r106) の文字列を読む。規則に合わない文字列には `None` を返す。`row` は r、`col` は c、`cols` は C である。
- `image` は、AppKit、Metal、CoreText を使わないので、ゴールデンテストで確かめられる。
- `mouse::cell` は、[位置](#位置-r113) の規則で、ポインタの位置をセルの `(row, col)` にする。`layout` は最後に描いたフレームの並びで、`size` はそのフレームの grid の `(cols, rows)` である。`cell` は、セルの幅と高さのピクセル数である。幅は、`layout` を作ったときの `cell_width` と同じにする。`x` と `y` は、セル `(0, 0)` の左上からのピクセル数で、負の値もとる。
- `mouse::Pointer::sends` は、[ボタン](#ボタン-r111-r117-r118) と [ポインタの移動](#ポインタの移動-r114) の規則で、`event` を送るかどうかを返す。`mouse` と `mousemoveevent` には、`Ui::mouse` と `Ui::mousemoveevent` を渡す。`event` には、`Press`、`Drag`、`Release`、`Move` を渡す。`Wheel` を送るかどうかは、[ホイール](#ホイール-r115) の規則で決まるので、`Wheel` は渡さない。
- `mouse::Scroll::wheel` は、1 回の `scrollWheel:` の量を受け取り、送る `Wheel` の向きと回数を返す。送るものがなければ `None` を返す。返す回数は 1 以上である。`precise` が true なら、`dx` と `dy` は、セルの幅と高さを 1 とした量である。false なら、行の数である。`began` は、`phase` が `began` かどうかである。規則は [ホイール](#ホイール-r115) にある。
- `mouse` は、AppKit、Metal、CoreText を使わないので、ゴールデンテストで確かめられる。
