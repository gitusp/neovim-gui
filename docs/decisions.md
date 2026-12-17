# 判断と根拠

この文書は、設計の主な判断とその根拠を記録する。測定は 2026-11-30 に、Apple M2 Pro、macOS 27.0.1、rustc 1.95.0 で行った。Neovim は、同じ日の 17:36 に Homebrew が 0.12.5 から 0.12.6 に更新した。D2、D3 の最初の測定、D9 は 0.12.5 で、D3 の再測定、D6、D7、D8、D15、D16 は 0.12.6 で測った。D3 は両方の版で同じ結果だった。ゴールデンテストは 0.12.6 で記録した。

## D1 winit を使わず、AppKit を直接使う

winit は macSKK が直接確定した文字を落とす。

- winit 0.30.13 と 0.31.0-beta.4 の `insertText:replacementRange:` は、直前に `setMarkedText` が呼ばれていた場合だけ、IME の確定として扱う。それ以外は通常のキー入力として送る。ソースで確認した。
- macSKK は、確定した文字を `setMarkedText` を経由せずに `insertText` で送る。`InputController.swift` の `case .fixedText` で確認した。IntelliJ にだけ回避策がある。
- そのため winit を使うと、かなモードで打った「あ」や「、」が `a` や `,` として届くはずだ。実機の IME では試していない。
- WezTerm は winit を使わず、自前の window 層で `NSTextInputClient` を実装している。

GUI は objc2 で AppKit を直接使い、`NSTextInputClient` を自分で実装する。

## D2 Metal を直接使う

GPU の初期化時間は、wgpu でも Metal 直でも同じだった。

| 方式 | 測ったもの | 結果 (15 回) |
|---|---|---|
| wgpu 30.0.2 | adapter、device、pipeline の作成 | 7.8 から 10.7 ms |
| Metal 直 | device と command queue の作成 | 10.2 から 11.8 ms |

どちらも、大半は Metal の device の作成にかかる。shader のコンパイルは OS のキャッシュに当たっている可能性があり、初回のコンパイルは測っていない。

速さでは差がないので、依存の少ない Metal 直を選ぶ。IME 層のためにどのみち macOS 専用になる。描画は 1 つのモジュールに閉じるので、後で wgpu に替えられる。

## D3 nvim を先に起動し、GPU の準備を並行して行う

`nvim --embed` に attach してから最初の `flush` までの時間を測った。

| 条件 | 結果 |
|---|---|
| `--clean` | 中央値 13 ms (15 回)。ばらつきは記録していない。2026-12-01 の測り直しでは、中央値 13.5 ms、13.1 から 14.3 ms (15 回) |
| ユーザーの設定 | 中央値 59.5 ms、56.9 から 63.8 ms (15 回) |
| ユーザーの設定で `init.lua` を開く | 最初の `flush` は 62.6 ms。その後 88、116、158 ms に `flush` が続き、最後の `flush` は 531 から 740 ms (10 回) |

`--clean` の行は、2026-12-01 に `tools/measure.py first-flush` で測り直した。マシンは同じ Apple M2 Pro で、macOS 27.0.1、nvim 0.12.6 である。nvim には `--clean -n -i NONE` を付けた。nvim を起動した直後に `nvim_ui_attach` を書き、書いてから最初の `flush` が届くまでを測った。先に 2 回を捨て、続く 15 回を数えた。load average は 2.5 だった。

- 同じ回の中で、`nvim_get_api_info` の返事を待ってから attach する起動も交互に測った。この起動では、中央値 5.5 ms、5.3 から 6.9 ms (15 回) だった。
- 差の約 8 ms は、nvim が UI の attach を待ち始めるまでの起動である。

GPU の初期化は約 10 ms なので、nvim の起動と並行して行えば、最初の `flush` の前に終わる。

## D4 拡張は ext_linegrid だけを使う

ユーザーの設定は ui2 を有効にしている。ui2 はコマンドラインとメッセージを grid の中に描く。`:abc` と打つと、カーソルは grid 1 の最終行に移り、列は 1 から 4 に進んだ。preedit と候補ウィンドウは、追加の拡張なしで cmdline の位置に出る。

後に、倍率の印を読むために、`ext_hlstate` も使うことにした ([D50](#d50-倍率の印はext_hlstate-で届くグループの名前で伝える))。

## D5 モードで IME を通すかどうかを決める

IME がキーを見るのは、アプリが `interpretKeyEvents` を呼んだときだけである。WezTerm でも、`macos_forward_to_ime_modifier_mask` に含まれない修飾付きのキーは IME を通らない。macSKK の利用者が mask に `CTRL` を足すのは、そのためである。

GUI は `interpretKeyEvents` を、IME を通すモードでだけ呼ぶ。normal モードの `j` は、macSKK の状態に関係なく `j` として届く。

## D6 モードの遅れを待ち合わせで隠さない

GUI がモードを知るのは、nvim がキーを処理した後である。`mode_change` が届くまでの時間を測った結果は次のとおり。

| 操作 | 最初の測定 (12 回) | 2026-12-01 の測り直し |
|---|---|---|
| `i` を送る (定常) | 中央値 1.57 ms | 中央値 0.96 ms、0.33 から 1.50 ms (60 回) |
| `<Esc>` を送る (定常) | 中央値 2.10 ms | 中央値 0.88 ms、0.28 から 1.93 ms (60 回) |
| 起動後に初めて `i` を送る | 10.37 ms | 中央値 0.97 ms、0.40 から 1.58 ms (12 回) |

最初の測定は、2026-11-30 に nvim 0.12.6 で行った。ばらつきは記録していない。10.37 ms が中央値か 1 回の値かも記録していない。nvim に渡した起動引数と設定も記録していない。

2026-12-01 に、`tools/measure.py mode-change` で測り直した。マシンは同じで、nvim は 0.12.6 である。nvim には `--clean -n -i NONE` を付けた。load average は 2.2 から 2.3 だった。

- nvim を 12 回起動した。各起動で、attach の後に nvim が 0.2 秒何も書かなくなってから、`nvim_input` で `i` を送った。
- 続けて `<Esc>` と `i` を交互に 5 回ずつ送った。各キーは、nvim が前のキーの後に 0.1 秒何も書かなくなってから送った。
- 時間は、`nvim_input` を書いてから、そのモードの `mode_change` を含む redraw の通知が届くまでである。
- 測り直しでは、起動後の最初の `i` も定常の `i` と変わらなかった。最初の測定の 10.37 ms との差の原因は確かめていない。

待ち合わせとして `nvim_get_mode` を試した。nvim は入力を処理している最中なら、返事を入力の処理が終わるまで遅らせる。`src/nvim/msgpack_rpc/channel.c` の 354 から 356 行目で確認した。

| 条件 | 結果 |
|---|---|
| 入力を待っている nvim に `i` と `nvim_get_mode` を送る | 10 回中 10 回、`i` が返った |
| `:sleep 200m` の実行中に `i` と `nvim_get_mode` を送る | 3 回中 3 回、古い `n` が返った |

`:sleep` や同期の LSP 要求のように、nvim が入れ子で待っている間は、待ち合わせが働かない。保証にならないので、待ち合わせは作らない。

経路を間違えても、macSKK が ascii モードなら届く文字は同じである。害が出るのは macSKK がかなモードのときで、モードを変えるキーの後、`mode_change` が届くまでの約 2 ms に打ったキーに限られる。`<Esc>` の直後のキーはかなの変換に入り、`i` の直後のキーは生で届く。`ModeChanged` から macism を呼ぶ WezTerm では、`<Esc>` の後に macism が切り替えを終えるまでの 20 ms 以上がこの時間にあたる。`macism` の起動だけで約 20 ms かかった (10 回)。この測定のばらつきは記録していない。

2026-12-01 に、`macism` の起動を `tools/measure.py macism` で測り直した。macism は 2.0.0 で、引数を付けずに起動した。引数がなければ、macism は今の入力ソースを表示するだけで、切り替えない。Python の `subprocess.run` で起動し、終わるまでを測った。先に 2 回を捨て、続く 10 回を数えた。load average は 1.9 だった。

| 起動したもの | 中央値 | 範囲 |
|---|---|---|
| `macism` | 23.4 ms | 23.0–23.6 ms |
| `/usr/bin/true` | 2.2 ms | 2.1–2.5 ms |

`/usr/bin/true` の時間は、Python からプロセスを起動するだけの時間である。macism 自身の起動は、約 21 ms と見ている。

## D7 `:` は生のキー、検索は IME を通し、入力ソースは切り替えない

`/` と `?` ではかなを入力するが、`:` はほぼ ascii だけを打つ。そこで cmdline の種類で経路を分ける。`:` は生のキーで送るので、IME がかなモードのままでも `:w` が打てる。`/`、`?`、`input()` は IME を通す。GUI は入力ソースを切り替えないので、insert で `<C-o>` を使っても、`<Esc>` で normal に出ても、かなモードは残る。

`mode_change` は `:` でも `/` でも `cmdline_normal` になる。種類を知るために、GUI は `CmdlineEnter` と `CmdlineLeave` のフックを nvim に入れ、`rpcnotify` で種類を受け取る。測った結果は次のとおり。

| 操作 | GUI に届いた順 |
|---|---|
| `:` | 種類 `:`、`mode_change cmdline_normal` |
| `/` | 種類 `/`、`mode_change cmdline_normal` |
| `?` | 種類 `?`、`mode_change cmdline_normal` |
| insert で `<C-o>:` | `mode_change normal`、種類 `:`、`mode_change cmdline_normal` |
| `:call input('x')<CR>` | 種類 `:`、…、種類空、種類 `@`、`mode_change cmdline_normal` |
| `:` の中で `<C-r>=`、`<Esc>` | 種類 `=`、種類 `:` |

種類は、いつも同じ操作の `mode_change` より前に届いた。経路を決めるときには、種類が分かっている。

GUI のチャンネル番号は、`nvim_exec_lua` の中の `nvim_get_chan_info(0)` では取れなかった。GUI は `nvim_get_api_info` で番号を得て、フックに渡す。

insert で `<C-o>` を押すと、nvim の `ModeChanged` は `i:niI` と `niI:i` で、`*:n` には一致しなかった。UI には `mode_change normal` と `mode_change insert` が届く。

種類 `-` も生のキーで送る。これは使う人が決めた。nvim 0.12.6 は、`confirm qa` の問い合わせを種類 `-` として知らせる。Dock の「終了」とウィンドウを閉じる操作は、この問い合わせを出す。IME を通すと、かなモードの macSKK では `y`、`n`、`c` がかなの入力の途中になり、問い合わせに答えられない。代わりに、`:insert` と `:append` では日本語を入力できなくなる。

以前は、cmdline 全体を IME に通し、macism の autocmd で ascii に戻す案だった。その案では、`:` を押してから macism が切り替えを終えるまでの 20 ms 以上の間に打った文字が、かなの変換に入るおそれがあった。今の案は入力ソースを切り替えないので、この遅れがない。

### cmdline を出てから mode_change が届くまで

cmdline のモードで IME を通すのは、種類が `/`、`?`、`@` のときだけにする。空文字列を含むほかの種類は、すべて生のキーで送る。

以前のルート表は、cmdline のモードで種類が空文字列なら IME を通していた。nvim は、コマンドを実行する前に `CmdlineLeave` を起こす。フックはそこで種類を空文字列にして知らせる。`mode_change normal` は、nvim が次に `flush` するまで届かない。その間、GUI が知っているモードは cmdline のままで、種類は空文字列である。そのため、`:` のコマンドを実行している間に打ったキーが IME に渡った。かなモードの macSKK では、先に打った `j` が preedit になり、後から届く `mode_change` がそれを破棄する。この順で `crates/core` の `Input` を動かして確かめた。フックの通知が届く前は、種類が `:` なので経路は生だった。経路を IME に変えていたのは、フックの通知である。

2026-12-01 に、種類が空になってから `mode_change normal` が届くまでの時間を測った。マシンは同じ Apple M2 Pro で、macOS 27.0.1、nvim 0.12.6 である。計測には、`tools/golden/golden.py` の `Nvim` を使う一時的なスクリプトを書いた。スクリプトはコミットしていない。

- nvim は `--embed --clean -n -i NONE` で起動し、80x24 で attach して、`crates/core/src/cmdtype_hook.lua` を入れた。
- nvim を 10 回起動した。各起動で、次の表の 2 つのコマンドを `nvim_input` で 1 回ずつ打った。コマンドの文字を送り、nvim が 0.3 秒何も書かなくなってから `<CR>` を送った。
- `:w` は、1 行のファイルを開き、その行を書き換えてから打った。ファイルの中身が変わったことを、毎回確かめた。
- 時間は、種類が空の通知を読み終えてから、`mode_change normal` を含む redraw の通知を読み終えるまでである。
- load average は 2.7 から 3.2 だった。

| コマンド | 中央値 | 範囲 |
|---|---|---|
| `:lua vim.uv.sleep(1500)` | 1502.36 ms | 1501.80–1503.28 ms |
| `:w` | 0.49 ms | 0.18–1.52 ms |

- 20 回のすべてで、種類が空の通知が先に届いた。`mode_change normal` は、別の読み取りで後から届いた。
- 種類が空の通知は、`<CR>` を書いてから 0.12 から 0.56 ms で届いた。
- `:lua vim.uv.sleep(1500)` の時間は、コマンドが動いている 1500 ms とほぼ同じである。`mode_change normal` は、コマンドが終わった後に届いた。
- [D6](#d6-モードの遅れを待ち合わせで隠さない) の約 2 ms の遅れと違い、この時間はコマンドが長く動くほど長くなる。

[philosophy.md](philosophy.md#キーを-ime-に通すかを決める) は、IME を通すのを insert、検索や `input()` の cmdline、terminal の間だけと決めている。種類が空文字列の cmdline は、そのどれでもない。

この規則で、正しくなくなる場面が 2 つある。

- フックが入る前に入った cmdline は、検索でも生のキーで送る。以前は IME を通していた。
- insert から `<C-o>:` や `<C-r>=` で入った cmdline を出ると、`mode_change insert` が届くまでのキーは生で届く。以前は IME を通していた。

cmdline に入る前のモードの経路を `Input` が覚えても、正しくなるのは `<C-r>=` だけである。`<C-r>=` は insert から直接 cmdline に入るので、覚える経路は IME になる。`<C-o>` を押すと、nvim は `:` より前に `mode_change normal` を送るので、覚える経路は生になる。nvim 0.12.6 で、`<C-r>=` のモードの並びを 3 回、`<C-o>:` の並びを 1 回確かめた。1 つの場面のために状態を足すことはしない。経路を間違えたキーは、ascii の文字として nvim に届く。preedit になって破棄されることはない。

### nvim 0.13 の Ex モード

nvim 0.13.0 では、Ex モードは cmdwin になった (news.txt)。`:exmode` か `1q:` で入る。コマンドの行は、`[Ex mode]` のバッファに insert で打つ。`gQ` は multicursor の操作になり、Ex モードに入らない。

2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で確かめた。nvim は、Homebrew の 0.13.0 と、公式の release の 0.12.7 (macOS arm64) である。

- `crates/core` の `Input` を本物の nvim で動かす一時的な接続テストを書いた。テストは `Session` で 80x8 で attach し、フックを入れる。コミットしていない。
- 各操作のキーを `Session::send_keys` で送り、0.4 秒待ってから、修飾キーのない `j` の経路を `Input` に聞いた。
- 各版で 3 回動かし、3 回とも同じだった。

| 版 | 操作 | モード名 | 種類 | `j` の経路 |
|---|---|---|---|---|
| 0.12.7 | `gQ` | `cmdline_normal` | `:` | 生 |
| 0.12.7 | Ex モードで `echo 1<CR>` | `cmdline_normal` | `:` | 生 |
| 0.12.7 | Ex モードで `visual<CR>` | `normal` | 空文字列 | 生 |
| 0.13.0 | `:exmode<CR>` | `insert` | 空文字列 | IME |
| 0.13.0 | Ex モードで `echo 1<CR>` | `insert` | 空文字列 | IME |
| 0.13.0 | Ex モードで `<Esc>` | `normal` | 空文字列 | 生 |
| 0.13.0 | `1q:` | `insert` | 空文字列 | IME |
| 0.13.0 | `gQ` | `normal` | 空文字列 | 生 |

- 0.13.0 の Ex モードでは、`CmdlineEnter` は起きなかった。種類は、入る前の空文字列のままだった。
- 0.13.0 の Ex モードで `echo 1<CR>` を打つと、nvim はその行を実行し、insert のまま次の行に移った。
- 40 列の grid で `1q:` を打つと、「Entering Ex mode.」の案内が 2 行になり、hit-enter の問い合わせで止まった (1 回)。80 列では止まらなかった。

GUI は、Ex モードのバッファを見分けない。経路は、ほかのバッファと同じく、モード名で決まる。かなモードの IME で Ex モードを使うと、打ったコマンドが変換に入る。見分けるには、モード名のほかに、今の窓が cmdwin かどうかを nvim から受け取る仕組みが要る。[D66](#d66-float-がカーソルを覆うときの-replace-も届いたモード名のとおりに扱う) と同じく、nvim が送らない情報を GUI の仕組みで補うことはしない。[philosophy.md の原則](philosophy.md#原則) の 5 に合わせ、実際に困る場面に出会ったら、検討し直す。

## D8 見た目は init.lua の guifont と linespace で決める

`guifont` と `linespace` は、変わると `option_set` で GUI に届く。nvim のドキュメントは、`guifont` の `hN` を高さ、`wN` を幅と定めている。

起動中に設定した `guifont` は、最初の `flush` より前に届いた。届いた順は、既定の `guifont`、`grid_resize`、設定した `guifont` と `linespace`、`grid_resize`、`flush` だった。確認には `--cmd` を使った。init.lua も最初の `flush` より前に読まれる。

golden の記録の 10 シナリオでも確かめた。nvim は 0.12.6 である。どのシナリオでも、attach の後の最初の redraw の通知に `guifont` と `linespace` の `option_set` があり、最初の `flush` は 2 つ目の通知にあった。`guifont` のシナリオでは、`--cmd` で設定した値も最初の `flush` より前に届いた。そのため GUI は、`flush` のときに `guifont` と `linespace` を見れば足りる。

PlemolJP の Medium は、ファミリー名 `PlemolJP Console NF Medium` として入っている。`mdls` で確認した。

## D9 terminal は nvim の :terminal を使う

`:terminal` で `seq 1 3000000` (30.7 MB) を流した。`seq` を単独で動かすと 0.45 秒かかる。

| `scrollback` | 最初の測定 | 2026-12-01 の測り直し (5 回) |
|---|---|---|
| 1 | 4.1 秒 | 中央値 4.14 秒、4.13 から 4.15 秒 |
| 10000 (既定) | 9.3 秒 (3 回) | 中央値 9.17 秒、9.10 から 9.29 秒 |
| 100000 | 51.2 秒 | 中央値 49.10 秒、48.85 から 49.12 秒 |

最初の測定は、2026-11-30 に nvim 0.12.5 で行った。1 と 100000 の回数は記録していない。どの行も、ばらつきは記録していない。

2026-12-01 に、`tools/measure.py terminal` で測り直した。マシンは同じで、nvim は 0.12.6 である。load average は 1.9 から 2.3 だった。

- nvim を `--embed --clean -n -i NONE` で起動し、80x24 の UI を attach した。
- `scrollback` を設定してから、`:terminal seq 1 3000000` を実行した。`seq` は macOS の `/usr/bin/seq` で、30666660 バイトを出力する。
- 時間は、その要求を書いてから、`TermClose` の autocmd が送った通知が届くまでである。nvim の中で `vim.uv.hrtime()` で測った時間との差は、どの回も 0.01 秒未満だった。
- 毎回、`seq` が終了コード 0 で終わったことと、buffer の最後の行が `seq` の最後の行と同じことを確かめた。
- 3 つの値を 1 回ずつ順に測る組を、5 回くり返した。100000 の 1 回に約 50 秒かかるので、全体が約 6 分で終わる 5 回にした。
- どの回も、nvim の CPU 時間と経過時間の差は 0.1 秒以内だった。nvim は、出力を流す間、ほぼずっと 1 つのコアの分の CPU を使っている。
- 100000 は、最初の測定より約 2 秒短く、差は 5 回の範囲より大きかった。最初の測定とは nvim の版が違い、測り方が同じかどうかも分からない。差の原因は確かめていない。

時間は scrollback の量で決まる。ビルドログのような普段の用途では困らないが、巨大な出力を流す用途には向かない。

## D10 nvim は login shell 経由で起動する

Dock から起動したアプリには、shell で設定した `PATH` が渡らない。`launchctl getenv PATH` は空だった。WezNote も `zsh -lc` で nvim を起動している。

`zsh -lc` は login shell だが、対話 shell ではない。だから `.zprofile` は読むが、`.zshrc` は読まない。nvim と、nvim が起動する LSP に要る `PATH` は `.zprofile` に置く。

2026-11-30 に確かめると、`.zshrc` にあった 2 つの設定が `-lc` に渡っていなかった。1 つは llvm の `PATH` で、もう 1 つは `mise activate zsh` である。そのため node、npm、clangd が見つからなかった。`mise activate zsh` は、プロンプトの hook で `PATH` を書き換えるので、プロンプトの出ない `-lc` では働かない。2 つとも `.zprofile` に移した。mise は、hook を使わない shims のディレクトリを `PATH` に足す形にした。

shell の起動にかかる時間を測った。条件は、`HOME`、`USER`、`SHELL`、`TERM` だけの環境で `true` を実行する、各 15 回、先に 2 回捨てる、である。macOS 27.0.1、zsh 5.9 で、nvim は起動していない。

| コマンド | 中央値 | 範囲 |
|---|---|---|
| `zsh -fc true` (rc を読まない) | 3.2 ms | 2.9–3.5 ms |
| `zsh -lc true` | 16.7 ms | 16.1–17.9 ms |
| `zsh -ilc true` | 61.6 ms | 59.9–63.4 ms |

- `-lc` は、rc を読まない場合より約 14 ms 遅い。nvim の起動中に window と GPU を準備するので (R1.2)、この差の多くはその準備に隠れると見ている。これは測っていない。
- `-ilc` なら `.zshrc` も読めるが、約 60 ms かかるので使わない。
- `.zprofile` で `eval "$(mise activate zsh --shims)"` を実行すると、mise の起動だけで 9.0 ms かかった (15 回、8.5–10.2 ms)。出力は shims のディレクトリを `PATH` に足す 1 行なので、その 1 行を直接書いた。
- 以前の記録では、`zsh -lc true` は初回が 320 ms、2 回目以降が約 50 ms だった (5 回)。今回の 16.7 ms との差の原因は確かめていない。

まずはこの方法を使う。遅いと分かったら、環境変数をキャッシュする方法を検討する。

## D11 macSKK を扱う terminal の失敗から規則を作る

macSKK の issue に、terminal での失敗が記録されている。GUI はそれぞれに対応する規則を持つ。

| 失敗 | 起きたアプリ | 対応する規則 |
|---|---|---|
| `l`、`q`、`C-j` でモードを切り替えると、その文字や改行が入る | Kitty、Alacritty、LINE。#119 | IME が callback を呼ばなければ何も送らない。R3.4 |
| `C-j` で確定すると文字が消え、改行が入る | Ghostty 1.1.1 から 1.4.0 未満。#442 | Ctrl 付きのキーも先に IME に渡す。R3.1 |
| marked text のない確定が落ちる | winit。D1 | `insertText` は常に送る。R3.5 |
| `cancel` に割り当てていない `<Esc>` が落ちる | この GUI。issue #4、D20、D22 | preedit のない `<Esc>` は IME に通さない。R3.14 |

WezTerm は `ImeDisposition` という 3 つの状態で同じ規則を実装している。`window/src/os/macos/window.rs` の 2761 行目付近で確認した。同じ箇所には、IME が b、f、j、m、p、q、v、x のキーリピートを飲み込むという記述がある。これらはアクセント候補のない文字なので、原因は長押しのアクセント入力だと推測している。GUI は `ApplePressAndHoldEnabled = NO` を登録する。

## D12 msgpack-rpc の変換は core の rpc モジュールに置く

nvim に送る要求の encode と、nvim から届くバイト列の decode は、どちらも `crates/core` の `rpc` モジュールに置く。

- AppKit に依存しないので、core の「純粋なロジック」に入る。app に置くと、ゴールデンテストが届かない。
- 送る側と受ける側を同じモジュールに置くと、msgpack の形を知る場所が 1 つになる。
- `Ui::feed` がバイト列を受け取る形では、`GetApiInfo` の返事を app が受け取れなかった。起動の手順 2 はその返事からチャンネル番号を取る。そこで decode を `ui` から外し、`ui` は通知を受け取る reducer だけにした。
- encode の期待値には、`golden.py` が nvim に送ったバイト列を使える。`golden.py` の packer は Rust とは別に書いたもので、nvim が受け付けた結果でもある。
- crate は分けない。core は crate 全体が純粋なロジックなので、モジュールの境界で足りる。

## D13 flush は redraw の通知の最後に来る

GUI は `flush` を受け取ったときだけ描く (R2.2)。`Ui::handle` は状態を書き換えるだけなので、`flush` を含む通知を適用したかどうかを返り値で知らせる。

この形は、`flush` の後に同じ通知の中で別のイベントが続かないことを前提にする。golden の記録の 10 シナリオにある redraw の通知 83 個を数えた。nvim は 0.12.6 である。

| 数えたもの | 結果 |
|---|---|
| `flush` を含む通知で、`flush` が最後でないもの | 0 個 |
| `flush` を 2 つ以上含む通知 | 0 個 |
| `mode_change` を 2 つ以上含む通知 | 0 個 |

`Input` には、通知ごとに最後のモードを渡す。3 行目の結果から、記録の範囲では、イベントごとに渡す場合と結果が変わらない。

## D14 guifont の名前は kCTFontNameAttribute で照合する

`guifont` の要素を読み込めたかどうかを、CoreText で確かめる方法を比べた。2026-11-30 に、macOS 27.0.1 で、9 つの名前を 1 回ずつ試した。結果は実行のたびに変わらないので、1 回とした。

| 名前 | `kCTFontFamilyNameAttribute` で照合 | `kCTFontNameAttribute` で照合 | `CTFontCreateWithName` |
|---|---|---|---|
| `SF Mono` | なし | なし | Helvetica |
| `Menlo` | Menlo-Regular | Menlo-Regular | Menlo-Regular |
| `Menlo-Regular` | なし | Menlo-Regular | Menlo-Regular |
| `Monaco` | Monaco | Monaco | Monaco |
| `Courier New` | CourierNewPSMT | CourierNewPSMT | CourierNewPSMT |
| `monospace` | なし | なし | Helvetica |
| `PlemolJP Console NF Medium` | PlemolJPConsoleNF-Medium | PlemolJPConsoleNF-Medium | PlemolJPConsoleNF-Medium |
| `PlemolJP Console NF` | PlemolJPConsoleNF-Regular | PlemolJPConsoleNF-Regular | PlemolJPConsoleNF-Regular |
| `NoSuchFont` | なし | なし | Helvetica |

照合には `CTFontDescriptorCreateMatchingFontDescriptor` を使い、一致した記述子の PostScript 名を書いた。

- `CTFontCreateWithName` は、ない名前にも Helvetica を返すので、読み込めたかどうかが分からない。
- `kCTFontNameAttribute` は、ファミリー名と PostScript 名の両方に一致する。`kCTFontFamilyNameAttribute` は PostScript 名に一致しない。
- `SF Mono` は、このマシンでは名前で見つからなかった。nvim の既定の `guifont` では、2 番目の Menlo が使われる。

## D15 nvim が決めた大きさでも描く

GUI は、最後に送った大きさと grid の大きさが一致する `flush` だけを描いていた。nvim がその大きさを受け付けないと、どの `flush` も一致せず、画面が止まる。

nvim を golden.py と同じ引数で起動し、40x8 で attach した後に `nvim_ui_try_resize` を送った。返ってきた `grid_resize` は次のとおりである。各条件 1 回。

| `-c` で足した設定 | 1x1 を送る | 13x1 を送る |
|---|---|---|
| なし | 12x3 | 13x3 |
| `set cmdheight=0 laststatus=0` | 12x1 | 13x1 |
| `set cmdheight=0 laststatus=3` | 12x2 | 13x2 |
| `set showtabline=2 cmdheight=2` | 12x4 | 13x4 |
| `vsplit \| split \| split` | 12x7 | 13x7 |

- 列の下限は、どの設定でも 12 だった。
- 行の下限は、設定とウィンドウの分割で 1 から 7 まで変わった。ウィンドウの最小の大きさを固定しても、一致しない場合が残る。
- 30x6 の grid で `:set lines=5` を実行すると、nvim は 30x5 の `grid_resize` を送った。`:set columns=20` では 20x5 になった。GUI は大きさを送っていないので、これも一致しない。

要求の後に届いたメッセージの順も調べた。設定は足さず、各要求を 10 回送った。

| 要求 | 届いた順 (10 回中 10 回) |
|---|---|
| `nvim_ui_attach` 40x8 | 返事、`grid_resize`、`flush` |
| `nvim_ui_try_resize` 30x6、80x24 | `grid_resize` と `flush`、返事、`flush` |
| `nvim_ui_try_resize` 1x1、12x2 | 12x3 の `grid_resize` と `flush`、返事、`flush` |

`nvim_ui_try_resize` の返事の後には、いつも `flush` がもう 1 つ来た。そこで GUI は、大きさの要求の返事が届いた後の `flush` を、大きさが一致しなくても描く。返事が届くまでは、一致しない `flush` を描かない (R4.7)。

## D16 起動の速さ (R7.1, R7.2)

GUI の起動を、一時的な計測コードで測った。計測コードはコミットしていない。release ビルドを `--clean -n -i NONE` で起動し、`timer_start` の `qa!` で終えた。時刻は、main の最初からのミリ秒である。先に 2 回起動して捨て、続く 15 回を数えた。

| 時点 | 中央値 | 範囲 |
|---|---|---|
| GPU スレッドが device、command queue、pipeline を作り終える | 17.6 | 13.5–21.9 |
| `NSApplication::sharedApplication` が戻る | 36.2 | 32.6–43.1 |
| ウィンドウを作り終え、`UiAttach` を送る | 67.3 | 59.7–74.9 |
| 最初の `flush` が reader に届く | 72.8 | 65.4–80.4 |
| main が最初の `flush` を扱う | 96.7 | 89.5–104.6 |
| 最初のフレームの `present` が戻る | 101.3 | 94.5–109.8 |
| `makeKeyAndOrderFront` と `activate` が戻る | 109.6 | 104.8–122.1 |

- R7.1 は満たした。GPU の準備は、15 回とも最初の `flush` が reader に届く前に終わった。差の中央値は 55.6 ms である。
- GPU の準備の大半は、Metal の device の作成である。中央値で 15 ms かかった。shader のコンパイルは 1 ms 未満で、OS のキャッシュに当たっていた。
- R7.2 は、`flush` をどこから数えるかで結果が変わる。
- main が `flush` を扱ってから `present` が戻るまでは、中央値 4.8 ms (4.6–5.4 ms) で、予算の 10 ms に収まった。そのうち、フレームを作る時間は 1.9 ms で、atlas へのラスタライズを含む。
- `flush` が reader に届いてから `present` が戻るまでは、中央値 29.1 ms (27.8–30.6 ms) で、予算を超えた。`flush` は main のキューで 24.2 ms (22.9–25.5 ms) 待った。main は `run` を呼んでから最初のブロックを実行するまでに 29.4 ms かかった。
- 最初のフレームが出るまでの時間を決めているのは、main の AppKit の起動である。`sharedApplication` に約 36 ms、ウィンドウの作成に約 31 ms、`run` から最初のブロックまでに約 29 ms かかった。描画は約 5 ms である。
- 最初の `flush` が届く時刻も、main に縛られている。`UiAttach` の大きさはウィンドウから計算するので、ウィンドウを作り終えるまで送れない。
- `--clean` では、起動時のフォントと nvim の `guifont` が同じなので、リサイズの往復はない。往復がある場合は、この節の後半で測った。

shader のキャッシュがない場合も測った。shader のソースの末尾に毎回違うコメントを足し、Metal に毎回コンパイルさせた。12 回測った。

| 時点 | 中央値 | 範囲 |
|---|---|---|
| main が最初の `flush` を扱う | 99.3 | 81.6–106.5 |
| GPU スレッドが device、command queue、pipeline を作り終える | 110.3 | 96.3–113.7 |
| 最初のフレームの `present` が戻る | 115.5 | 101.4–119.0 |

- shader のソースからのコンパイルに、約 92 ms かかった。
- R7.1 は満たさなかった。12 回とも、GPU の準備は最初の `flush` が reader に届いた後に終わった。main は GPU スレッドを、中央値 11.0 ms (4.2–14.8 ms) 待った。
- main が `flush` を扱ってから `present` が戻るまでは、中央値 16.3 ms で、R7.2 の予算も超えた。
- ビルドし直した後の最初の起動でも、GPU の準備に 107 ms かかった (1 回)。Metal のキャッシュは実行ファイルごとにできると見ている。これは確かめていない。
- shader をビルド時に metallib にすれば、このコンパイルはなくなるはずである。このマシンには Xcode の `metal` がある。まだ試していない。

`.app` にすれば AppKit の起動が速くなるかも測った。60fdb3f の release ビルドを、そのままの実行ファイルと、`.app` に入れた同じ実行ファイルで、交互に起動した。どちらも `open` を使わずに直接起動した。起動してから、そのプロセスのウィンドウが画面に出るまでを、`CGWindowListCopyWindowInfo` を 0.5 ms ごとに調べて測った。先に 2 回ずつ捨て、続く 10 回ずつを数えた。load average は 1.1 から 1.5 で、別の作業のビルドが同時に動いていた。このビルドは、まだ Metal で描いていない。

| 起動したもの | 中央値 | 範囲 |
|---|---|---|
| そのままの実行ファイル | 138.0 ms | 129.0–155.0 ms |
| `.app` の中の実行ファイル | 138.7 ms | 128.4–150.8 ms |

差は、回ごとのばらつきより小さかった。`.app` にしても、AppKit の起動は縮まない。

この結果から、次のように決めた。

- R7.2 は、main が `flush` を扱ってから数える。`flush` が reader に届いてから main が扱うまでの待ちは、AppKit の起動で決まり、描画では縮められない。
- shader は、起動のたびにソースからコンパイルする。キャッシュがないのは、ビルドし直した後の最初の起動だけである。そのときの遅れは、最初のフレームで約 11 ms である。metallib にするとビルドに Xcode の `metal` が要るので、そうしない。R7.1 と R7.2 は、shader のキャッシュがある起動で測る。

R7.2 を、この定義で測り直した。af0b513 の release ビルドに、一時的な計測コードを入れた。計測コードはコミットしていない。GUI は `run_inactive` で起動し、アプリを前面に出さなかった。nvim は v0.12.6 で、`--clean -n -i NONE` を付け、`timer_start` の `qa!` で終えた。macOS 27.0.1 で、表示倍率は 2 である。次の 2 つの条件を交互に起動した。

- 追加の引数なし。起動時のフォントと nvim の `guifont` が同じなので、リサイズの往復はない。
- `--cmd 'set guifont=Menlo:h16'` を足す。最初の `flush` で grid の大きさが変わるので、GUI は `TryResize` を送る。最初のフレームは、その返事の後の `flush` で描く。

条件ごとに、先に 2 回を捨て、続く 10 回を数えた。どれも shader のキャッシュがある起動である。load average は 1.2 から 1.6 だった。単位は ms で、中央値と範囲を示す。

| 区間 | 追加の引数なし | `guifont=Menlo:h16` |
|---|---|---|
| main が最初の `flush` を扱ってから、最初のフレームの `present` が戻るまで (R7.2) | 5.1 (4.4–5.2) | 15.1 (14.5–18.5) |
| main が最初の `flush` を扱ってから、`TryResize` を送るまで | — | 0.2 (0.2–0.2) |
| `TryResize` を送ってから、次の `flush` が reader に届くまで | — | 0.1 (0.1–0.1) |
| その `flush` が reader に届いてから、main が扱うまで | — | 10.8 (10.1–13.9) |
| main が描く `flush` を扱ってから、`present` が戻るまで | 5.1 (4.4–5.2) | 4.1 (3.8–4.3) |

- R7.2 は、リサイズの往復がない起動では満たした。往復がある起動では満たさなかった。
- 往復がある起動の時間を決めているのは、main のキューでの待ちである。nvim は `TryResize` に約 0.1 ms で応えた。その後の `flush` は、main のキューで約 11 ms 待った。
- 待ちの間、main は眠っていなかった。main の run loop に observer を足して、別の 2 回で調べた。
- 2 回とも、待ちのうち 8.2 ms は、run loop に入るときに呼ばれる別の observer の中で過ぎた。その callout は `UC::LoopTapCFRunLoop::onEntry` で、AppKit が `UCLoopTapCFRunLoop` の関数を import している。中で何をしているかは調べていない。ウィンドウの最初の更新だと見ている。
- 往復がない起動では、最初の `flush` を扱う main のブロックで描くので、フレームはこの待ちより前に出る。
- 描画の約 4〜5 ms のうち、フレームを作るのは 1.0〜1.9 ms で、atlas へのラスタライズを含む。drawable の取得に約 1 ms、`present` に約 1.8 ms かかった。

`present` が戻った時刻は、ウィンドウが画面に出た時刻ではない。そこで、同じ 2 つの条件で、起動してからウィンドウが画面に出るまでを外から測った。8e431cf の release ビルドで、`run_inactive` を呼ぶだけの example を作り、`--instance ""` を付けて起動した。そのプロセスのウィンドウが画面に出たことを、`CGWindowListCopyWindowInfo` を 0.5 ms ごとに調べて知った。2 つの条件を 12 回ずつ交互に起動し、先の 2 回ずつを捨てた。始めたときの load average は 4.0 で、直前のビルドの負荷が残っていた。

| 条件 | 中央値 | 範囲 |
|---|---|---|
| 追加の引数なし | 143.4 ms | 132.2–164.2 ms |
| `--cmd 'set guifont=Menlo:h16'` | 126.7 ms | 116.4–130.0 ms |

- リサイズの往復がある起動のほうが、ウィンドウが先に画面に出た。往復によって、ウィンドウが出る時刻は遅れていない。
- 往復がない起動も、main のキューでの約 11 ms の待ちと同じ AppKit の処理を払う。ただし `present` の後に払うので、R7.2 の区間には入らない。これは推測で、確かめていない。
- 往復がない起動のほうが遅い理由は、調べていない。
- そのため、往復がある起動の R7.2 の超過は、描画とリサイズの手順を変えて直すものではないと判断した。

## D17 Ctrl と Cmd のキーは performKeyEquivalent で受ける

AppKit がキーをどのメソッドに渡すかを調べた。NSView のサブクラスを first responder にした小さなアプリを作り、`NSEvent.keyEvent(with:…)` で作ったキーを `NSApp.sendEvent` に渡した。ビューの `performKeyEquivalent:` は NO を返した。macOS 27.0.1 で、各キーを 1 回ずつ試した。

| キー | ウィンドウが key のとき | key でないとき |
|---|---|---|
| `j`、`Tab` | `keyDown:` | `keyDown:` |
| Ctrl+a、Ctrl+Space、Cmd+s | `performKeyEquivalent:`、`keyDown:` | `keyDown:` |
| Ctrl+Tab、Ctrl+Shift+Tab | `performKeyEquivalent:` だけ | `keyDown:` |
| Ctrl+Esc | `performKeyEquivalent:`、修飾なしの Esc の `performKeyEquivalent:`、`doCommandBySelector:` の `cancel:` | `keyDown:` |

- key window では、Ctrl+Tab と Ctrl+Shift+Tab は `keyDown:` に届かなかった。AppKit はその前に、非公開のメソッド `_wantsKeyDownForEvent:` をビューに問い合わせた。YES を返すと `keyDown:` に届いた。
- winit は `_wantsKeyDownForEvent:` で YES を返し、Ctrl-Tab と Ctrl-Esc を受けている。winit-appkit 0.31.0-beta.4 の `view.rs` で確認した。
- GUI は非公開のメソッドに頼らない。key window では、Ctrl か Cmd を含むキーはどれも、`keyDown:` より先に `performKeyEquivalent:` に届いた。そこで GUI は、そのキーを `performKeyEquivalent:` で受けて YES を返す。
- key でないウィンドウのキーは、どれも `performKeyEquivalent:` を通らずに `keyDown:` に届いた。

ウィンドウを key にするには、試験のアプリを前面に出す必要があった。前面に出ている約 1 秒の間に、別のアプリに向けた実際のキー入力が 2 回とも試験のアプリに届いた。そのため、`crates/app` の AppKit のテストはアプリを前面に出さない ([testing.md](testing.md#cratesapp-の-appkit-テスト))。

GUI は最初のフレームで `activate` を呼ぶ。以前の AppKit テストは bin と同じ `run` で GUI を起動していたので、`activate` が成功することがあった。テスト中に、使う人が別のアプリで打ったキーが GUI に 2 回届いた。

`activate` を呼ばないだけでは足りなかった。使う人が前面のターミナルで AppKit テストを実行すると、`activate` を呼ばない GUI も、最初のフレームの直後に active になった (1 回)。Claude Code のシェルから同じように起動した小さなアプリは、`activate` を呼ばなければ active にならなかった (1 回)。違いは、キーを押した直後に前面のアプリから起動したかどうかだと見ている。これは確かめていない。

そこで、今のテストは `run_inactive` で GUI を起動する。`run_inactive` は activation policy を `Prohibited` にし、`activate` も呼ばない。`Prohibited` のアプリのウィンドウも、画面に出てスクリーンショットを撮れることを確かめた。`Accessory` のアプリのウィンドウも同じだった。テストは、条件を待つ間 `NSApp.isActive()` が false であることを確かめる。使う人が前面のターミナルで実行すると、`Prohibited` にした後のテストは、最後まで一度も active にならずに通った (1 回)。

## D18 ウィンドウの四辺に 6 ポイントの余白を付ける

余白なしで描くと、ウィンドウの角の丸みで、四隅のセルが少し欠けた。

角の丸みの半径を、D16 の作業で撮ったウィンドウの画像から測った。macOS 27.0.1 で、表示倍率は 2 である。`screencapture -o -l` で影なしに撮った 1156 × 672 ピクセルの画像を使い、上から各行で alpha が 255 になる最初の列を調べた。1 枚の画像を 1 回調べた。

| 上からの行 | alpha が 255 になる最初の列 |
|---|---|
| 4 | 17 |
| 10 | 9 |
| 22 | 2 |
| 40 | 1 |

- 半径 r の円弧では、上から y の行の端は `r - √(r² - (r - y)²)` にある。4 行目、10 行目、22 行目からそれぞれ半径を解くと、32.7、32.4、33.4 ピクセルになった。半径は約 32 ピクセル、つまり約 16 ポイントである。
- 余白が p のとき、角のセルの角の点が円弧の内側にある条件は `p ≥ r × (1 - 1/√2)` である。r が 16 ポイントなら、p は 4.7 ポイント以上になる。
- 円弧の縁は約 1 ピクセルぼかして描かれるので、5 ポイントでは縁に触れる。そこで 6 ポイントにした。
- 角の丸みの半径を得る公開の API はない。macOS の版で半径が変わったら、この値を測り直す。

## D19 present のたびに Core Animation の transaction を commit する

ウィンドウを移ったときなどに、画面の変化が操作 1 つ分遅れることがあった。次のキーを押すと、遅れていた変化が画面に出た。使う人の設定には lualine.nvim がある。

再現する手順を作った。GUI を `run_inactive` で起動し、AppKit テストと同じ経路でキーを送った。nvim は v0.12.6 で、`--clean -n -i NONE` を付けた。`vsplit` でウィンドウを左右に分け、lualine と同じ仕組みで statusline を書き直す設定を足した。lualine は `WinEnter` で書き直しを予約し、16 ms ごとのタイマーで予約を実行する。`<C-w>l` と `<C-w>h` を交互に 30 回送った。毎回、`Ui` の statusline が書き直された後で 200 ms 待ち、その間はキーもほかのイベントも送らなかった。それから、ウィンドウサーバーからウィンドウの画像を取り、今のウィンドウとして描かれた statusline が `Ui` と同じかを比べた。macOS 27.0.1 で、表示倍率は 2 である。

5220af6 の debug ビルドでは、30 回中 15 回、画面が前の状態のままだった。計測コードを入れた実行で、遅れた回を調べた。

- 遅れた回のすべてで、最後のフレームの `MTLDrawable` の presented handler が、次のキーを送るまで呼ばれなかった。呼ばれたときの `presentedTime` は 0 で、そのフレームは一度も画面に出なかった。
- 遅れた回でも、nvim は `flush` を送り、GUI はそのフレームを描いて `present` していた。`nextDrawable` が nil を返したことはなかった。[描く flush](spec.md#描く-flush-r47) の規則で描かなかった `flush` もなかった。
- 遅れたフレームは、後から空の transaction を commit しても、`CATransaction.flush` を呼んでも、画面に出なかった (7 回中 7 回)。

GUI は `presentsWithTransaction` を true にし、フレームを暗黙の transaction で `present` していた。暗黙の transaction は、main の run loop が 1 回まわるごとに commit される。reader から main へのブロックが溜まっていると、main は run loop の 1 回の間に `flush` を 2 つ以上描くことがある。

1 つの transaction で drawable を 2 つ `present` したときに何が出るかを確かめた。1 つの明示的な transaction の中で、赤一色の drawable を `present` し、続けて本来のフレームを `present` した。ウィンドウはほかのウィンドウに隠れていたので、画面に出るものはウィンドウサーバーの画像で確かめた。

| `present` の仕方 | ウィンドウに出たもの |
|---|---|
| 2 つを 1 つの transaction で `present` する | 赤 (6 回中 6 回) |
| 赤の transaction を commit してから、本来のフレームを別の transaction で `present` する | 本来のフレーム (6 回中 6 回) |
| 1 つの transaction で、2 つの `present` の間にレイヤーの背景色を変える | 赤 (6 回中 6 回) |

- 1 つの transaction に drawable が 2 つあると、Core Animation は先の drawable を表示した。後の drawable は表示しなかった。
- run loop の出入りを記録した 12 回では、遅れた 6 回のすべてで、最後の 2 つの `present` が run loop の同じ 1 回の中にあった。遅れなかった 6 回では、最後の `present` は 1 回の中で 1 つだけだった。このときもウィンドウは隠れていた。
- 既定の背景色を変える 2 つの `flush` では、run loop の出入りを記録した 10 回のすべてで、同じ 1 回の中にあっても遅れなかった。記録しなかった実行では、同じ手順で 10 回中 5 回と 3 回中 3 回遅れた。この違いの理由は調べていない。

`present` の仕方を変えて、lualine の設定で比べた。debug ビルドに一時的な計測コードを入れた。各条件を 30 回ずつ 2 回実行した。ウィンドウは画面に見えていて、presented handler の `presentedTime` が 0 でない回があった。

| `present` の仕方 | 画面が前の状態のままだった回数 |
|---|---|
| 暗黙の transaction で `present` する (今の仕方) | 16, 20 |
| `waitUntilScheduled` の代わりに `waitUntilCompleted` で待つ | 12, 19 |
| `present` の直後に `CATransaction.flush` を呼ぶ | 0, 0 |
| `present` を明示的な transaction で囲む | 0, 0 |
| `presentsWithTransaction` を false にし、`presentDrawable:` を使う | 0, 0 |

- GPU の仕事が終わるまで待っても、遅れは残った。GPU の速さは原因ではない。
- `present` ごとに transaction を commit すると、遅れはなくなった。

GUI は、`present` の直後に `CATransaction.flush` を呼ぶ。

- 暗黙の transaction が開いているときに明示的な transaction を始めると、入れ子になる。入れ子の transaction は、外側の transaction と一緒に commit される。これは Core Animation の文書によるもので、試していない。
- GUI は `present` の前にレイヤーの背景色を変えることがあり、そのとき暗黙の transaction が開く。そのため、明示的な transaction で囲む方法は選ばなかった。`flush` は暗黙の transaction を commit する。
- `presentsWithTransaction` を false にすると、フレームがウィンドウの表示やレイヤーの変更と同じ transaction に入らなくなる。[ビューとレイヤー](spec.md#ビューとレイヤー-r46-r47-r56) の約束が変わるので、選ばなかった。
- 最初のフレームは、ウィンドウを表示する前に commit される。そのため、空のウィンドウが見えないことは変わらない。

`flush` の時間も測った。5220af6 の release ビルドに一時的な計測コードを入れ、`flush` を呼ぶ版と呼ばない版を交互に起動した。条件は D16 の R7.2 の測り直しと同じで、リサイズの往復はない。先に 2 回ずつ捨て、続く 10 回ずつを数えた。load average は 2.3 から 2.0 だった。単位は ms で、中央値と範囲を示す。

| 区間 | `flush` なし | `flush` あり |
|---|---|---|
| main が最初の `flush` を扱ってから、最初のフレームの `present` が戻るまで (R7.2) | 4.78 (4.51–5.38) | 4.86 (4.64–5.35) |
| 最初のフレームの `CATransaction.flush` | — | 0.08 (0.06–0.10) |

- 差は、回ごとのばらつきより小さかった。R7.2 の予算の 10 ms に収まる。
- lualine の設定でウィンドウを 30 回移る実行を 2 回したときは、251 フレームの `flush` が中央値 0.09 ms、90 パーセンタイル 0.13 ms、最大 2.4 ms だった。このときウィンドウは隠れていた。

修正の前後で、再現の手順を計測コードなしで 1 回ずつ実行した。debug ビルドで、ウィンドウが見えていたかは記録していない。2 つの `flush` の手順は、AppKit テストの 2 番目の条件と同じ形である。`<D-r>` で CursorLine を赤にして `redraw` し、青にする。main は、Cmd+r を送ったブロックの中で 200 ms 待つ。

| 手順 | 5220af6 (修正の前) | bbb3021 (修正の後) |
|---|---|---|
| lualine の設定でウィンドウを移る | 30 回中 15 回 | 30 回中 0 回 |
| 2 つの `flush` を run loop の 1 回で描く | 10 回中 10 回 | 10 回中 0 回 |

- 表の数は、画面が前の状態のままだった回数である。
- 修正の前は、2 つの `flush` の手順で、ウィンドウは 10 回とも赤のままだった。

## D20 insertText の制御文字は取り除かない

後の実機の確認で、この節の修正では issue #4 が直らないと分かった。macSKK が `insertText` で送る ESC は、ビューに届かない。issue #4 の修正は [D22](#d22-preedit-のない-esc-は-ime-に通さない) にある。

issue #4 では、insert モードで `<Esc>` を押しても normal モードに戻らなかった。使う人の macSKK 2.18.3 はかなモードで、`cancel` を Ctrl+g だけに割り当てている。macSKK の既定の設定は、`<Esc>` と Ctrl+g を `cancel` に割り当てる。

macSKK 2.18.3 のソースで、どの操作にも割り当てていない `<Esc>` の扱いを確かめた。表の文字列は、使う人の設定 `showsMarkedTextMarker = NO` のときのものである。

| 状態 | macSKK が呼ぶ callback |
|---|---|
| 未確定の文字列がない | `insertText("\u{1b}")` |
| `k` の後 | `setMarkedText("\u{1b}")` |
| `K` の後 (▽) | `setMarkedText("")`、`setMarkedText("\u{1b}")` |

- 未確定の文字列がないと、[`StateMachine.swift`](https://github.com/mtgto/macSKK/blob/2.18.3/macSKK/StateMachine.swift) の `handleNormal` は `handleNormalPrintable` に進む。ESC はローマ字の規則にないので、`addFixedText` が `event.characters` をそのまま確定する。
- 未確定の文字列があると、`handleComposingPrintable` が ESC を未確定の文字列に足す。
- どの状態でも、macSKK はキーを処理したと返す。そのため AppKit は `doCommandBySelector` を呼ばない。
- 3 行目の空文字列は、[`InputController.swift`](https://github.com/mtgto/macSKK/blob/2.18.3/macSKK/InputController.swift) の回避策が送る。この回避策は、未確定の文字列が ▽ と 1 文字だけのときに働く。

WezTerm は、`insertText` の文字列をそのまま pty に書く。`window.rs` の `insert_text_replacement_range` は、1 文字の文字列を `KeyCode::Char` にする。[termwiz の `input.rs`](https://github.com/wezterm/wezterm/blob/main/termwiz/src/input.rs) は、修飾のない `Char` をその文字のまま書く。ただし、ESC が WezTerm に届くかどうかは確かめていない ([D22](#d22-preedit-のない-esc-は-ime-に通さない))。

GUI は、`insertText` の文字列から制御文字を取り除いていた。そのため ESC は空になり、GUI は何も送らなかった。この規則に測定の根拠はなかった。

nvim は、`nvim_input` で受けた ESC のバイトを `<Esc>` として扱う。nvim 0.12.6 を `--clean -n -i NONE --headless` で 3 回動かし、3 回とも次の結果だった。

- `nvim_input("\27")` の後の `keytrans(getcharstr(-1, {simplify = false}))` は `<Esc>` だった。先読みは残らなかった。
- `nvim_input("ix\27")` の後、モードは `n`、行は `x` だった。

そこで GUI は、`insertText` の制御文字を取り除かずに送る。`setMarkedText` の制御文字は、これまでどおり取り除く。macSKK の互換モードが、marked text で `"\x0c"` を送るからである (R3.6)。

未確定の文字列があるときの `<Esc>` では、insert モードを抜けない。macSKK が ESC を未確定の文字列に足すからである。WezTerm にも同じ callback が届き、何も送らない。`<Esc>` で未確定の文字列を取り消したいなら、macSKK の `cancel` に `<Esc>` を割り当てる。

テンキーの Enter も、macSKK のどの操作にも割り当てられていない。WezTerm の `window.rs` によると、テンキーの Enter の `characters` は Ctrl+c と同じ `"\u{3}"` である。macSKK はそれを `insertText` で確定するので、nvim は `<C-C>` として受け取るはずだ。WezTerm でも同じになる。これは確かめていない。

### 前面にないアプリでは、キーは macSKK に届かない

AppKit テストと同じ `run_inactive` で GUI を起動し、`sendEvent:` でキーを送った。macOS 27.0.1、nvim 0.12.6 で、各キーを 1 回ずつ送った。キーは macSKK に届かなかった。

- 入力ソースは macSKK のかなモードだった。ビューの `inputContext` の `selectedKeyboardInputSource` も `net.mtgto.inputmethod.macSKK.hiragana` だった。
- `NSTextInputContext.currentInputContext` は nil だった。アプリは active でなく、ウィンドウは key でなかった。
- `k` は `insertText("k")` で届き、`<Esc>` は `doCommandBySelector` の `cancelOperation:` で届いた。macSKK に届いたなら、`k` は marked text になる。
- ビューの `inputContext` の `activate` を呼んでも、結果は同じだった。
- AppKit テストの手順 13 でも、かなモードの `a` は `a` のまま入った (1 回)。

そのため、本物の macSKK の動きは AppKit テストでは確かめられない。アプリを前面に出す方法は、使う人のキーを奪うので、AppKit テストでは使わない ([D17](#d17-ctrl-と-cmd-のキーは-performkeyequivalent-で受ける))。前面に出せば本物の macSKK に届くことは、[次の節](#前面のアプリではcgevent-から作ったキーは-macskk-に届く) に書いた。そこで、ビューの `interpretKeyEvents:` を、上の表のとおりに callback を呼ぶものに差し替えて確かめた。キーを受けてから nvim に送るまでの残りの経路は、GUI のものをそのまま使った。各状態 1 回である。

| 状態 | 修正前 | 修正後 |
|---|---|---|
| 未確定の文字列がない | 何も送らず、insert のまま | ESC を送り、normal に戻った |
| `k` の後 | preedit を消し、何も送らず、insert のまま | 修正前と同じ |
| `K` の後 | preedit を消し、何も送らず、insert のまま | 修正前と同じ |

本物の macSKK での確認は、[testing.md の手動確認](testing.md#手動で確認すること) で行う。

### 前面のアプリでは、CGEvent から作ったキーは macSKK に届く

2026-12-05 に、GUI を前面に出して、本物の macSKK にキーを届けられるかを確かめた。

- Apple M2 Pro、macOS 27.0.1、macSKK 2.23.0、nvim 0.12.7 (`--clean -n -i NONE`) で確かめた。
- 使い捨ての example で、`run_inactive` で GUI を起動した。前面に出すときは、activation policy を `Regular` にし、`activateIgnoringOtherApps:` を呼び、ウィンドウを key にした。
- キーは、AppKit テストと同じく、ウィンドウの `performKeyEquivalent:` に渡し、NO なら `NSApp` の `sendEvent:` に渡した。キーはプロセスの中で送ったので、アクセシビリティの許可は要らない。
- イベントは 2 通りで作った。`NSEvent` の `keyEventWithType:…` と、`CGEventCreateKeyboardEvent` の CGEvent から `eventWithCGEvent:` で作ったものである。
- 入力ソースを macSKK のかなモードにしてから、insert モードで `K` と `a` を送った。macSKK に届けば、marked text の `▽か` ができる。
- 4 つの組み合わせを 3 回ずつ動かし、3 回とも同じ結果だった。

| アプリ | イベント | 結果 |
|---|---|---|
| 前面 | CGEvent から作ったもの | marked text の `▽か` ができた |
| 前面 | `keyEventWithType:` | `Ka` がそのままバッファに入った |
| 前面でない | CGEvent から作ったもの | marked text はできず、バッファにも何も入らなかった |
| 前面でない | `keyEventWithType:` | `Ka` がそのままバッファに入った |

- 前面の 2 つでは、`NSTextInputContext.currentInputContext` があり、ウィンドウは key だった。それでも、`keyEventWithType:` のイベントは macSKK に届かなかった。
- CGEvent から作ったイベントだけが届く理由は、調べていない。
- 同じ方法で、ascii モードから `C-j` でかなモードに入り、`Kanji` を打つと、marked text ができた (1 回)。issue #111 の、予約行のない見出しの上の preedit は、この方法で確かめた。

そのため、GUI を前面に出せば、本物の macSKK の動きをプロセスの中から確かめられる。ただし、前面に出している間、使う人のキーは GUI に入る。AppKit テストは前面に出さないので、この方法を使わない。

## D21 文字の形は font smoothing なしでラスタライズする

GitHub issue #5 で、GUI の文字が少しぼやけて見えると報告があった。比べる相手は WezTerm である。WezTerm と同じフォントにした後も、ぼやけて見えると報告があった。

2026-11-30 に、macOS 27.0.1 で調べた。ディスプレイは 3840 × 2560 ピクセルで、表示倍率は 2 である。nvim は 0.12.6 で、`guifont` は `PlemolJP Console NF Medium:h12:w7`、`linespace` は 2 である。文字の色は `#24292f`、背景の色は `#ffffff` にした。使っている github_light の既定の色である。

まず、画面の画素が atlas の形のままかを確かめた。`run_inactive` で GUI を動かし、`screencapture -o -l` でウィンドウを撮った。`書 機 曜 あ m e a g l H |` の 11 文字の画素は、atlas の形を shader と同じ式で背景に重ねた値と、すべて一致した。画面は 3 回撮り、3 枚とも全画素が同じだった。

- 表示倍率、レイヤーの拡大、文字の位置、atlas の標本化は、ぼやけの原因ではない。

次に、文字の形の作り方を比べた。形の比較は、結果が実行で変わらないので 1 回とした。

- GUI の形は、font smoothing を有効にした不透明な context に、黒い背景で白く描いた形と、バイト単位で一致した。Menlo と PlemolJP の 12 文字ずつ、計 24 文字のすべてで一致した。
- macOS は、透明な context に白で描く文字にも font smoothing を掛け、暗い背景の明るい文字として太らせていた。
- GUI はこの alpha をすべての前景色に使うので、明るい背景の暗い文字も同じだけ太る。
- font smoothing を切った CoreText の形は、FreeType 2.13.3 で hinting なしに描いた形とほぼ同じだった。PlemolJP の 12 文字で、coverage の合計は 1560.9 ピクセルと 1570.1 ピクセルだった。画素ごとの差は、8 ビットの値で平均 3.25 だった。
- WezTerm 20250428 は、dpi が 100 以上のディスプレイでは、FreeType の hinting を使わない。WezTerm は sRGB の surface に描くので、文字の縁は線形の光で重なる。
- WezTerm は前面に出るので動かさなかった。WezTerm の見た目は、FreeType の形を線形の光で重ねて再現した。

11 文字の濃さと線の数を比べた。濃さは、各画素の文字の色の割合を線形の光で求め、合計したピクセル数である。線の数は、各画素の列と各画素の行で、濃さが 50% 以上の連なりを数えた合計である。隣の線との隙間がつぶれると、線の数は減る。

| 描き方 | 濃さ | 線の数 |
|---|---|---|
| 変更前の GUI の画面 | 2167.5 | 631 |
| CoreText、font smoothing なし、sRGB の値で重ねる | 1689.8 | 775 |
| CoreText、font smoothing なし、線形の光で重ねる | 1467.5 | 821 |
| CoreText、font smoothing あり、白い背景に暗い文字を描く | 1919.6 | 732 |
| WezTerm の再現 | 1474.5 | 820 |

- 変更前の GUI は、WezTerm より 47% 濃く、線の数は 77% だった。
- 差が一番大きい `書` では、線の数が WezTerm の 146 に対して 54 だった。画の多い漢字では、線の間がつぶれていた。
- font smoothing を切ると、濃さは WezTerm の 1.15 倍、線の数は 95% になる。
- 残る差は重ね方である。font smoothing なしの形を線形の光で重ねると、WezTerm とほぼ同じになる。
- 重ね方は変えない。font smoothing の太りは、白で描いたことによる誤りである。重ね方は誤りではなく、見た目の選択である。
- macOS の通常の文字は、表の 4 行目である。濃さは、sRGB の値で重ねたときの方が近い。

font smoothing を切った後の GUI の画面も、同じ条件で 3 回撮った。3 枚とも全画素が同じだった。11 文字の濃さは 1689.8、線の数は 775 で、表の 2 行目と一致した。`書` の線の数は 54 から 133 になった。

## D22 preedit のない `<Esc>` は IME に通さない

D20 の修正の後も、issue #4 は直らなかった。かなモードの macSKK で「あ」を確定した後に `<Esc>` を押しても、insert モードのままだった。

2026-12-01 に、macOS 27.0.1、macSKK 2.18.3、nvim 0.12.6 で調べた。macSKK の設定は D20 と同じで、`cancel` は Ctrl+g だけである。GUI に、`keyDown:`、`performKeyEquivalent:`、`NSTextInputClient` の callback のすべてを時刻つきで記録させた。使う人が実機のキーボードで、各キーを 1 回ずつ押した。nvim は `--clean -n -i NONE` で起動した。同時に、`log stream` で macSKK のプロセスのログを取った。

| キー | GUI に届いた callback | macSKK のログ |
|---|---|---|
| `a` | `insertText("あ")` | `Inserting text`、`-insertText:… invoked` |
| `<Esc>` | なし | `Inserting text`、`-insertText:… invoked` |

- macSKK は、D20 でソースから読んだとおり、ESC を `insertText` で確定した。
- その ESC は、GUI のビューに届かなかった。`insertText:`、`doCommandBySelector:`、`cancelOperation:` のどれも呼ばれなかった。
- macSKK とビューの間にある IMK か AppKit が、ESC を捨てている。どちらが捨てているかは分からない。
- `Disposition` は `Untouched` のままなので、GUI は何も送らなかった (R3.4)。
- D20 の確認では、偽の macSKK がビューの callback を直接呼んだ。そのため、この層を通らず、修正が効くように見えた。
- WezTerm も同じ層を通るので、ESC は WezTerm にも届かないと考えられる。確かめていない。

GUI はこの層を変えられない。そこで、preedit がないときの `<Esc>` は、IME を通す経路でも IME に通さず、生のキーとして送る。

- preedit がなければ、`<Esc>` で取り消す未確定の文字列はない。
- preedit があるときの `<Esc>` は、これまでどおり IME に通す。未確定の文字列の扱いは IME が決める。今の設定の macSKK は、ESC を未確定の文字列に足し、insert のままになる (D20)。
- GUI は、IME の状態を preedit でしか知らない。marked text が空のまま未確定の状態にある IME では、`<Esc>` は生で届くと考えられる。確かめていない。

### アプリの中で作ったキーは、前面でも macSKK に届かない

実機のキーボードの前に、GUI を前面に出して `sendEvent:` でキーを送った。アプリは active で、ウィンドウは key だった。`currentInputContext` は nil ではなかった。3 回試した。1 回目はテストのバイナリのまま動かし、2 回目と 3 回目は `.app` に入れて動かした。1 回目と 2 回目は、別のプロセスから入力ソースをかなモードに切り替えた。3 回目は、起動の時点で入力ソースがかなモードで、`selectedKeyboardInputSource` も `net.mtgto.inputmethod.macSKK.hiragana` だった。

- 3 回とも、`a` は `insertText("a")` で届いた。macSKK に届いたなら、`a` は「あ」になる。
- 3 回目に押した Ctrl+j は、`doCommandBySelector` の `noop:` で届いた。macSKK に届いたなら、Ctrl+j はかなモードに切り替え、callback は呼ばれない。
- アプリの中で作ったキーは、前面にあっても macSKK に届かない。本物の macSKK の動きは、手動確認でしか確かめられない。
- 1 回目と 2 回目では、`error messaging the mach port for IMKCFRunLoopWakeUpReliable` が出力された。実機のキーボードの実行でも出たので、届かない原因ではない。

## D23 preedit のカーソルは選んだ範囲の終わりに置く

GitHub issue #7 で、2 つの報告があった。複数の文字を変換すると、カーソルが 1 文字目に来る。確定の後に、2 文字が一瞬見えないことがある。1 つ目をこの節で、2 つ目を [D24](#d24-確定した-preedit-は次の-flush-まで描く) で扱う。

[D22](#d22-preedit-のない-esc-は-ime-に通さない) と同じ実機の記録で、`Nihongo` を打ち、スペースで変換した。macSKK 2.18.3 が呼んだ callback は次のとおりである。記録は 1 回である。

| 操作 | `setMarkedText` の文字列 | selected |
|---|---|---|
| `Nihongo` を打ち終える | `にほんご` | `{4, 0}` |
| スペースで変換する | `日本語` | `{0, 3}` |

- 打っている途中の範囲は長さが 0 で、位置は打った文字の後ろである。
- 変換の後は、変換した語の全体が選んだ範囲になる。
- GUI は、カーソルを `selected.location` に置いていた。そのため、変換の後はカーソルが先頭の文字に来た。
- WezTerm は `selectedRange` を使わない。カーソルを未確定の文字列の全体に重ねて描く。`wezterm-gui/src/termwindow/render/screen_line.rs` の `cursor_range` で確認した。

GUI は、カーソルを選んだ範囲の終わりに置く。変換の後は語の右隣に来る。長さが 0 の範囲では、位置はこれまでと変わらない。

長さが 1 以上の範囲の描き方は、[D65](#d65-変換中の文節はime-が選んだ範囲を反転して描く) で変えた。今は範囲を反転して描き、カーソルは描かない。

## D24 確定した preedit は次の flush まで描く

GitHub issue #7 の 2 つ目の報告である。確定の後に、2 文字が一瞬見えないことがある。

GUI は、preedit が変わると `flush` を待たずに描き直していた。`insertText` は、preedit を消し、確定した文字列を nvim に送る。確定した文字列が grid に入るのは、nvim の次の `flush` である。そのため、その間に描いたフレームには、preedit も確定した文字列もなかった。次の `flush` までに画面が更新されたときだけ、文字が消えて見える。報告の「時がある」は、これで説明できる (推測)。

2026-12-01 に、macOS 27.0.1、nvim 0.12.6 で、AppKit テストの手順 11 で確かめた。行 2 に `▽か` の preedit があり、行 2 は cursorline の色である。main スレッドを止めたまま `insertText("漢字")` を呼び、200 ms 後にウィンドウを撮った。`か` の 2 セルで、行の背景色と違う画素を数えた。

| 描き方 | 回数 | 背景色と違う画素 |
|---|---|---|
| preedit を消したらすぐ描き直す (修正前) | 3 | 3 回とも 0 |
| 次の `flush` まで描き直さない (修正後) | 3 | 3 回とも 676 |

そこで、`insertText` の確定で preedit が消えるときは描き直さない。前のフレームの preedit が、nvim の次の `flush` のフレームまで残る。

- `Input` は、この場合に `ClearPreedit` ではなく `ClearPreeditAtFlush` を返す。GUI は preedit を持つのをやめるが、描き直さない。
- `hasMarkedText` は、すぐに NO を返す。IME から見ると、確定は終わっている。
- 空の `insertText`、空の `setMarkedText`、`unmarkText` では、nvim に何も送らないので、次の `flush` が来るとは限らない。これらでは、これまでどおりすぐに描き直す。
- 確定した文字列と最後の preedit が違うとき、たとえば `k` の preedit が `か` で確定したときは、次の `flush` まで `k` が見える。

## D25 dim は前景色と背景色を半分ずつ混ぜて描く

GitHub issue #9 で、Claude Code の入力欄の placeholder の色が濃いと報告があった。Claude Code は、nvim の `:terminal` の中で動かしている。

2026-12-01 に、nvim 0.12.6 で原因を確かめた。

- Claude Code 2.1.332 は、placeholder の文字列を `dim` で装飾する。配布物の中の placeholder を作る処理で確かめた。
- 同じ配布物の style の表で、`dim` は SGR 2 で始まり、SGR 22 で終わる。SGR 2 は faint とも呼ぶ。
- nvim の `:terminal` は、SGR 2 の文字を、`rgb_attr` に `dim: true` を持つ `hl_attr_define` で UI に伝える。`--clean -n -i NONE` の nvim に UI として attach し、`:terminal printf` で SGR 2 の文字を出して確かめた。3 回とも同じだった。
- GUI は `dim` を読んでいなかった。そのため、dim の文字を、普通の文字と同じ色で描いていた。

terminal によって、dim の描き方は違う。次の 3 つは、2026-12-01 の各 main branch のソースで確かめた。

| terminal | dim の描き方 |
|---|---|
| Ghostty | 文字を不透明度 0.5 で背景に重ねる。0.5 は `faint-opacity` の既定値である。macOS では、非線形の値のまま重ねる。 |
| kitty | 文字を不透明度 0.4 で背景に重ねる。0.4 は `dim_opacity` の既定値である。 |
| WezTerm | OpenType の太さの値を 300 下げた書体で描く。その書体がなく、Regular 以上の書体で描くときは、文字の色の明るさを 0.5 倍にする。 |

GUI は、Ghostty の既定と同じく、dim の文字を不透明度 0.5 で背景に重ねた色で描く。そのために、前景色を背景色と半分ずつ混ぜる。GUI は sRGB の値のまま重ねるので、混ぜた色で描いた文字は、不透明度 0.5 で重ねた文字と同じ色になる。

- 背景色に近づけるので、明るい背景でも暗い背景でも薄く見える。
- 明るさを下げる描き方では、明るい背景の dim の文字がかえって濃くなる。今使っている github_light の背景は `#ffffff` である ([D21](#d21-文字の形は-font-smoothing-なしでラスタライズする))。
- 色だけで決まるので、atlas とフォントは変えない。細い書体を使う描き方では、結果がフォントの書体の揃い方で変わる。
- 割合は Ghostty の既定値の 0.5 にした。kitty の 0.4 とは見比べていない。
- github_light の前景色 `#24292f` の dim は、`#929497` になる。

同じ日に、macOS 27.0.1 の AppKit テストの手順 15 で、ウィンドウに出た色を確かめた。前景色が `#fe0000`、背景色が `#0000fe` の dim の `█` で、セルの中央の色を撮った。修正前は、`crates/core` が `dim` を読み、フレームが `dim` を使わない状態である。

| 描き方 | 回数 | セルの中央の色 |
|---|---|---|
| `dim` を使わない (修正前) | 3 | 3 回とも、10 秒待っても `#fe0000` のまま |
| 前景色と背景色を半分ずつ混ぜる (修正後) | 3 | 3 回とも `#7f007f` |

## D26 アイコンは Neovim のロゴを CC BY 3.0 の表示つきで使う

GitHub issue #6 で、アイコンの希望が出た。Neovim のアイコンを、ライセンスに配慮して使う。

2026-12-01 に、ロゴのライセンスを確かめた。

- neovim.io のトップページは、「Neovim logo by Jason Long, CC BY 3.0」と書いている。`neovim/neovim.github.io` の `layouts/home.html` の 131 行目と 132 行目である。
- `neovim/neovim` の README には、今はロゴのライセンスの記述がない。
- ロゴのファイルは、`neovim/neovim.github.io` の `static/logos/` にある。マークだけのものは `neovim-mark.svg` と `neovim-mark-flat.svg` である。

CC BY 3.0 は、作り替えも配布も認める。条件は次のとおりである。

- 作者の名前を示す。
- ライセンスの名前と URL を添える。
- 作り替えたものでは、元の作品に基づくことを示す。
- 作者が推奨していると思わせない。

GUI は次のように示す。

- `assets/icon/README.md` に、作者、ライセンス、元のファイル、手を加えた内容を書く。
- リポジトリの README のライセンスの節に、アイコンだけは CC BY 3.0 であることと、この GUI が Neovim の公式のものではないことを書く。
- `.app` の `NSHumanReadableCopyright` に、作者、ライセンス、URL を書く。

形は、白い角丸の正方形の中央に、`neovim-mark.svg` を変えずに描く。

- macOS 26 以降の Dock は、角丸の正方形でないアイコンを、灰色の角丸の正方形に入れて表示する。そのため、マークだけでなく背景が要る。この Mac で、マークだけのアイコンは試していない。
- マークの色の一部は半透明である。SVG のグラデーションの不透明度は 0.8 から 0.84 である。背景の色で見た目が変わる。
- 透明、白、`#1e2127` の 3 つの背景で描き比べた。白の背景で、neovim.io のページと同じ色に見えた。
- 角丸の正方形の大きさと角の半径は、macOS のアイコンの格子に合わせた。
- macOS 27.0.1 で、作った `.app` のアイコンを `NSWorkspace.icon(forFile:)` で描かせた (1 回)。灰色の枠には入らず、システムの角丸の形と質感を重ねた白いアイコンになった。Dock の表示は確かめていない。

## D27 手元の最後の flush だけを描く

GitHub issue #24 で、`:G push` の後に GUI が長い間止まることがある、と報告があった。秘密鍵のパスフレーズを聞かれたときに起きるらしい。

使う人の lazy-lock.json にある vim-fugitive の 3b753cf で、`:Git push` が git を待つ仕組みを読んだ。

- nvim では、git を `jobstart()` で pty の中に起動する。ssh は、この pty を `/dev/tty` として開き、パスフレーズを聞く。
- git が終わるまで、fugitive は `jobwait([job], 1)` と `getchar(1)` を繰り返す。git の出力は cmdline に出し、打ったキーは `getchar()` で受けて git に送る。

nvim 0.12.6 を `--embed --clean -n -i NONE` で起動し、GUI と同じ引数で attach した。届いた redraw の通知を数えた。各 1 回である。

| nvim でしたこと | `flush` の数 | 通知の中身 |
|---|---|---|
| `sleep 2` の job を `jobwait([j], 1)` の繰り返しで待つ | 2.01 秒で 1736 | 1734 個が `busy_stop`、`busy_start`、`flush` |
| `getchar(1)` だけを 2 秒繰り返す | 0 | なし |
| fugitive の `:Git push` で、パスフレーズの問い合わせを 3 秒待つ | 3.0 秒で 2354 以上 | 2354 個が `busy_stop`、`busy_start`、`flush` |

- `flush` は `jobwait()` から来る。1 秒あたり約 870 回である。
- `busy_stop` と `busy_start` が続けて来るので、画面は変わらない。

問い合わせの間の GUI の遅れを測った。本物の鍵、ssh-agent、リモートは使わず、偽の ssh を `core.sshCommand` に入れた。偽の ssh は `/dev/tty` を開いてパスフレーズを聞き、正しければ手元の bare リポジトリに push する。nvim は `--clean -n -i NONE` に、fugitive だけを runtimepath に足して起動した。問い合わせを開いたままにし、パスフレーズを `--listen` のソケットから送った。その後、nvim の既定の背景色を赤にした。nvim がその色を持ってから、ウィンドウサーバーの画像がその色になるまでの時間を、遅れとした。2026-12-01 に、macOS 27.0.1、M2 Pro、60 Hz の表示で測った。load average は約 2 だった。

| GUI の起動の仕方 | ビルド | 問い合わせ | 回数 | 遅れ |
|---|---|---|---|---|
| `run_inactive` で、前面に出さない | debug | 5 秒 | 2 | 29.2 秒、29.1 秒 |
| `run_inactive` で、前面に出さない | release | 5 秒 | 1 | 29.2 秒 |
| `run_inactive` で、前面に出さない | release | 20 秒 | 1 | 117.1 秒 |
| terminal の中から。制御端末がある | release | 5 秒 | 1 | 29.9 秒 |
| `.app` を `open -n` で。Dock と同じく制御端末がない | release | 5 秒 | 1 | 27.6 秒 |
| 比較のため、push せずに背景色だけを変える | debug | なし | 1 | 0.019 秒 |

- 起動の仕方で、遅れは変わらなかった。偽の ssh は、どの起動の仕方でも job の pty を開いた。GUI の制御端末は関係しない。
- terminal と `.app` の回では、パスフレーズは送ってから 0.021 秒と 0.046 秒で偽の ssh に届いた。nvim は止まっていない。
- 同じ手順を nvim の TUI で pty の中で動かした。問い合わせは 0.11 秒で terminal に出た。パスフレーズを打つと、push は 0.11 秒で終わった。ui2 を有効にした回では、0.16 秒と 0.11 秒だった。各 1 回である。

遅れている間の main を `sample` で 3 秒調べた。debug ビルドで、1766 回の標本のうち、1763 回が `on_output` の中にあった。そのうち 1394 回は `CAMetalLayer` の `nextDrawable` で待っていた。`frame::build` は 326 回だった。

- main は `flush` のたびにフレームを描き、1 フレームごとに `nextDrawable` で drawable が空くのを待つ。
- 遅れから計算すると、main は 1 秒あたり約 140 フレームを描いたことになる。この値は計算したもので、測ってはいない。nvim は 1 秒あたり約 870 回 `flush` を送るので、描いていない `flush` が溜まり続ける。
- reader は読むたびに main へブロックを送る。main の遅れは、問い合わせが開いている時間に比例して伸びる。

キーが待つ時間も調べた。前面に出さない GUI は、macOS からキーを受け取らない。そこで、main の run loop に 50 ms ごとのタイマーを入れ、200 ms より長く動かなかった間を記録した。AppKit のキーのイベントも、同じ run loop で扱われる。release ビルドで、各 1 回である。

| 問い合わせ | 200 ms より長い間 |
|---|---|
| 5 秒 | 0.7 秒、5.5 秒 |
| 20 秒 | 0.8 秒、5.4 秒、36.8 秒、94.5 秒 |

- 20 秒の回では、36.8 秒の間が、問い合わせが開いてから 6 秒後に始まり、パスフレーズを送ってから 23 秒後まで続いた。
- その間に打ったキーは、nvim に届かない。パスフレーズが届かなければ git は待ち続け、nvim は `flush` を送り続ける。GUI の遅れは伸び続ける。これが「interactive なときに固まる」の正体と考える。この因果は推論で、GUI でキーを打って確かめてはいない。
- TUI も同じ `flush` を受け取る。画面が変わらなければ、terminal にはほとんど書かない。

GUI は、手元にあるメッセージのうち、最後の `flush` だけを描く。

- reader は、main がまだ受け取っていないバイト列があれば、その後ろに新しいバイト列を足す。main へのブロックは増やさない。main が描いている間に届いた `flush` は、次のブロックでまとめて扱う。
- 描かない `flush` も、状態には適用する。画面に出ないのは、次のフレームより前に置き換わる状態だけである。
- `flush` の途中の状態は描かない (R2.2)。main は、手元の最後の `flush` までのメッセージを扱ってから描き、残りのメッセージはその後で扱う。
- `flush` を含むかどうかは、`Ui::handle` と同じ規則で `ui::flushes` が答える。
- 1 つのブロックで描くのは 1 回までになる。経路の変化で破棄した preedit も、ブロックの中では描き直さない ([D36](#d36-経路の変化で破棄した-preedit-は次の-flush-まで描く))。それでも、2 つのブロックが run loop の 1 回の中で動くことはある。そのため、`present` のたびに `CATransaction.flush` を呼ぶ規則 ([D19](#d19-present-のたびに-core-animation-の-transaction-を-commit-する)) は残す。

ほかに 2 つの方法を考えた。

- 前のフレームと同じインスタンスの列なら、`present` しない。fugitive の待ちは直るが、画面が変わる `flush` が速く続くと、同じように遅れる。`flush` のたびにインスタンスの列を作る仕事も残る。
- `flush` のたびに `Ui` を写しておき、描けるときに最後の写しを描く。`flush` のたびに grid 全体を写すことになる。手元の最後の `flush` を探せば、写さずに済む。

同じ手順で、修正の後の遅れを測った。release ビルドである。各条件を 2 回測った。1 回目は、reader から main への受け渡しを `Inbox` 型に分ける前のコードで測った。受け渡しの規則は同じである。

| GUI の起動の仕方 | 問い合わせ | 遅れ | 200 ms より長い run loop の間 |
|---|---|---|---|
| `run_inactive` で、前面に出さない | 5 秒 | 0.026 秒、0.009 秒 | 2 回ともなし |
| `run_inactive` で、前面に出さない | 20 秒 | 0.003 秒、0.025 秒 | 2 回ともなし |
| terminal の中から。制御端末がある | 5 秒 | 0.000 秒、0.029 秒 | 測っていない |
| `.app` を `open -n` で。Dock と同じく制御端末がない | 5 秒 | 0.022 秒、0.007 秒 | 測っていない |

- terminal の 1 回目の遅れは、計測の手順で -0.001 秒と出た。ソケットから色を確かめ終える前に、ウィンドウはその色になっていた。
- AppKit テストの手順 16 は、修正の前に 2 回とも失敗した。11.0 秒と 12.0 秒たっても、ウィンドウは前の背景色のままだった。修正の後は 3 回とも通った。

## D28 GUI は nvim のプロセスが終わったら終わる

GitHub issue #14 で、nvim が終わっても GUI が終わらないことがあると報告があった。

GUI は `$SHELL -lc 'exec nvim --embed …'` で nvim を起動する。login shell の `.zprofile` が背景のジョブを起こすと、そのジョブは shell の stdout を受け継ぐ。shell の stdout は、GUI が読む pipe である。以前の reader は stdout の終わりを読んでから終了を知らせたので、GUI はジョブが終わるまで終わらなかった。その間、Cmd-Q と閉じるボタンは `confirm qa` を送るだけで、何も起きなかった。

2026-12-01 に、`qa!` から `Output::Exited` までの時間を測った。条件は次のとおりである。

- macOS 27.0.1、zsh 5.9、nvim 0.12.6 で、debug ビルドの `nvim::spawn` を一時的なテストから呼んだ。テストはコミットしていない。
- `ZDOTDIR` で `.zprofile` を差し替えた。nvim は `--clean -n -i NONE` で起動した。
- 起動のたびに、`rpcnotify` の往復で nvim が要求を受けることを確かめてから、`qa!` を送った。
- load average は、修正前が 3.0 から 4.6、修正後が 2.5 から 2.7 だった。

| reader | `.zprofile` | 回数 | 中央値 | 範囲 |
|---|---|---|---|---|
| stdout の終わりを待つ (修正前) | なし | 12 | 0.75 ms | 0.63–0.80 ms |
| stdout の終わりを待つ (修正前) | `sleep 15 &!` | 3 | 14997 ms | 14993–14997 ms |
| kqueue でプロセスの終了も待つ (修正後) | なし | 12 | 0.60 ms | 0.57–0.72 ms |
| kqueue でプロセスの終了も待つ (修正後) | `sleep 15 &!` | 12 | 0.64 ms | 0.60–0.74 ms |

修正前の `sleep 15 &!` の 3 回は、どれも `sleep` が終わる時刻に `Exited` が届いた。時間を決めていたのは `sleep` の長さである。修正後の 12 回では、`sleep` が stdout を持ったまま、`Exited` が届いた。測り終えた 1.5 秒後に、12 個の `sleep` がすべて動いていることを `ps` で確かめた。

reader は、stdout とプロセスの終了を kqueue で同時に待つ。別のスレッドで `wait` して終了を知らせる案は採らなかった。reader が `read` で止まっている間に知らせると、pipe に残ったバイト列と知らせの順序が決まらないからである。背景のジョブが持つ stdout を、GUI から閉じる手段はない。

nvim が起こした子プロセスは、GUI への pipe を受け継がなかった。`--embed` の nvim で、`vim.uv.spawn` に `stdio = {nil, 1, nil}` を渡して `sleep 20` を起こしても、`qa!` の後すぐに stdout の終わりが届いた (1 回)。`--headless` の nvim で同じことをすると、stdout は `sleep` が終わるまで閉じなかった (1 回)。`--embed` の nvim は、RPC に使う stdout を fd 1 から移していると見ている。これは確かめていない。そのため、テストは login shell の `.zprofile` で背景のジョブを起こす。

### 待ち始める前に終わったプロセス

reader がプロセスを kqueue に足すより先に、shell のプロセスが終わることがある。このとき、`kevent` は `ESRCH` で失敗する。reader は、この失敗をプロセスの終了として扱う。その時点で pipe にあるバイト列を読んで main に渡し、`wait` して終了を知らせる。失敗をエラーとして扱うと、reader は pipe にあるバイト列を読まずに終了を知らせることになる。

2026-12-12 に、終わったプロセスを足したときの `kevent` の結果を測った。条件は次のとおりである。

- Apple M2 Pro (Mac14,12)、macOS 27.0.1 で、Python 3.15.2 の `select.kqueue` を使った。nvim は起動していない。スクリプトはコミットしていない。
- reader と同じく、`EVFILT_PROC` と `NOTE_EXIT` を `EV_ADD | EV_ONESHOT` で足し、event を受け取る場所は渡さなかった。
- 足す直前に、`ps -o stat=` で子プロセスの状態を確かめた。
- 各行を 20 回ずつ測る手順を、2 度実行した。load average は 1.3 から 1.6 だった。

| 子プロセス | 足す直前の状態 | 回数 | 結果 |
|---|---|---|---|
| `/bin/sleep 5` | 動いている | 40 | 40 回とも足せた。event はなかった |
| `/usr/bin/true` | 終わったが、親が `wait` していない (zombie) | 40 | 40 回とも `ESRCH` |
| `/usr/bin/true` | 親が `wait` した後 | 40 | 40 回とも `ESRCH` |

reader は、プロセスを足した後で `wait` する。そのため、GUI で起こるのは 2 行目の場合である。

`nvim::spawn` を通すテストでは、この場合を起こせなかった。同じ日に、debug ビルドの reader に一時的な記録を足して数えた。記録はコミットしていない。nvim は 0.13.0 で、`--clean -n -i NONE` を付けた。login shell は zsh 5.9 である。load average は 1.0 から 1.8 だった。

- 起動引数に `--badflag` を足すテストだけを、50 回実行した。nvim は stdout に何も書かずに終わる。reader は、50 回ともプロセスを足せた。足し終えたのは、shell を起動する `Command::spawn` が戻ってから、中央値 84 µs (67–612 µs) 後である。reader がプロセスの終了を知ったのは、中央値 23.1 ms (22.3–39.4 ms) 後である。
- `crates/app` の単体テストをすべて並列に動かす実行を、20 回繰り返した。reader は、320 回の起動のすべてでプロセスを足せた。

上の 50 回では、reader が足し終えてからプロセスの終了を知るまでに、22.2 ms 以上あった。`ESRCH` になるのは、shell を起動した GUI が、reader が足すまでにそれだけ遅れたときだと見ている。これは起こして確かめていない。そのため、テストは `nvim::spawn` を通さず、終わったプロセスの pipe と pid を、reader の読む関数に直接渡す。

## D29 csh と tcsh には対応しない

GitHub issue #18 で、`SHELL` が `/bin/tcsh` か `/bin/csh` だと、GUI が何も示さずに終了コード 0 で終わると報告があった。login shell の `PATH` に nvim がないときも、同じように終わった。Dock から起動すると、使う人には理由が分からない。

2026-12-01 に、macOS 27.0.1 の tcsh 6.21.00 で確かめた。`/bin/csh` も同じ結果だった。各 1 回である。

| コマンド | 結果 |
|---|---|
| `tcsh -lc 'echo hi'` | ``Unknown option: `-lc'`` |
| `tcsh -l -c 'echo hi'` | ``Unknown option: `-l'`` |
| `tcsh -c "printf '%s\n' 'a!b'"` | `b: Event not found.` |
| 単一引用符の中に改行を含む `tcsh -c` | `Unmatched '''.` |

- csh 系の shell は、`-l` をほかのフラグと一緒に受け付けない。`-l` なしでは login shell にならず、`.login` の `PATH` が nvim に渡らない (R1.1)。
- 単一引用符の中でも `!` を履歴の置き換えとして扱い、改行を受け付けない。GUI の引用は POSIX shell の規則なので、`!` や改行を含む引数は nvim に届かない (R1.3)。

GUI は csh と tcsh に対応しない。`SHELL` のパスの最後の要素が `csh` か `tcsh` なら、nvim を起動せずに理由を示して終わる。csh 系の shell を使う人は、`SHELL` に POSIX shell を設定した上で GUI を起動する。

shell が `-lc` を受け付けないことや、`PATH` に nvim がないことは、GUI からは区別できない。どちらも、nvim の返事が届かないまま shell のプロセスが終わる。そこで GUI は、`GetApiInfo` の返事が届く前に shell のプロセスが終わったら、shell のコマンドと終了状態を alert で示す。

初めは、shell のプロセスが stdout に 1 バイトも書かずに終わったことで判断した。これでは、login shell の設定が stdout に何かを書くと、alert が出ない。2026-12-01 に、一時的な `HOME` と `ZDOTDIR` の `.zprofile` に `echo 'Welcome to this Mac'` と `PATH=/usr/bin:/bin` を書き、`SHELL=/bin/zsh` で GUI の実行ファイルを起動した。zsh は `command not found: nvim` を標準エラーに書いた。GUI は alert を出さずに、終了コード 0 で終わった (1 回)。`echo` の行が、nvim の stdout と同じ pipe に届いたからである。

GUI が起動時に送る要求に、動いた nvim は返事をする。nvim 0.12.6 を `--clean -n -i NONE` と次の引数で `nvim::spawn` から起動し、要求を送って、終わるまでに届いたバイト数と返事を調べた。測定は 2 回で、送った要求が違う。

- 測定 1 は 2026-12-01 に行った。`UiAttach` (80x24) と `GetApiInfo` を、この順に送った。GUI が `SetClientInfo` を送るようになる前である ([D33](#d33-gui-のチャンネルの種類は-msgpack-rpc-にする))。
- 測定 2 も 2026-12-01 に行った。`Session::start` と同じく、`SetClientInfo`、`UiAttach` (80x24)、`GetApiInfo` を、この順に送った。macOS 27.0.1、`SHELL=/bin/zsh` (zsh 5.9) で、debug ビルドの一時的なテストから呼んだ。テストはコミットしていない。

どちらの測定も、引数ごとに 10 回で、毎回同じ結果だった。

| 足した引数 | 測定 1 のバイト数 | 測定 1 の返事 | 測定 2 のバイト数 | 測定 2 の返事 |
|---|---|---|---|---|
| `-c qa!` | 37980 | `GetApiInfo`、`UiAttach` の順 | 37985 | `GetApiInfo`、`SetClientInfo`、`UiAttach` の順 |
| `--cmd qa!` | 37997 | `GetApiInfo`、`UiAttach` の順 | 38002 | `GetApiInfo`、`SetClientInfo`、`UiAttach` の順 |
| `-c cq` | 37996 | `GetApiInfo`、`UiAttach` の順 | 38001 | `GetApiInfo`、`SetClientInfo`、`UiAttach` の順 |
| `--badflag` | 0 | なし | 0 | なし |
| `--version` | 0 | なし | 0 | なし |
| `--help` | 1582 | なし | 1582 | なし |

測定 2 で返事が届いた引数では、バイト数が測定 1 より 5 バイト多い。`SetClientInfo` への返事 `[1, 1, nil, nil]` は、msgpack で 5 バイトである。`SetClientInfo` を足しても、`GetApiInfo` の返事は最初に届いた。

そのため、動いた nvim が終わったときに alert が出ることはない。`--badflag` では、nvim が理由を標準エラーに書いて終了状態 1 で終わるので、alert が出る。`--version` でも alert が出る。`--embed` の nvim は、版を stdout にも標準エラーにも書かずに、終了状態 0 で終わった (1 回)。`--help` でも alert が出る。説明を stdout に書くが、返事はせずに終了状態 0 で終わる。Dock から起動した GUI では、この説明も見えない。

## D30 nvim が自分で変えた大きさは、ウィンドウの大きさで戻す

GitHub issue #12 で、modeline の `columns=10000 lines=1000` で grid が 10000 列 1000 行になり、GUI が止まると報告があった。この状態は、ウィンドウの大きさを変えるまで続いていた。

2026-12-01 に、Apple M2 Pro、macOS 27.0.1、nvim 0.12.6 で確かめた。同じマシンでほかの作業が動いていて、10 コアの load average は 2.2–4.2 だった。

### 修正前の flush

GUI の release ビルドに一時的な計測コードを足して測った。計測コードはコミットしていない。nvim には `--clean -n -i NONE` と、`timer_start` で `qa!` を実行する `-c` を付けた。ファイルは起動引数で開いた。ウィンドウの内側は 80 列 24 行である。main が 1 つの `flush` を扱う時間を、`Session::until_flush` と `App::flushed` に分けて測った。

issue のファイルは次の 2 行である。

```
x
# vim: set columns=10000 lines=1000 :
```

nvim が送った `flush` は 3 つで、grid の大きさは順に 10000x24、10000x1000、10000x1000 だった。

| ファイル | 回数 | 10000x1000 の `flush` の `App::flushed` | ピークの RSS |
|---|---|---|---|
| issue のファイル | 7 | 595.4–603.7 ms (14 個、中央値 599.8 ms) | 379.1–379.6 MB |
| 10000 文字の `x` の行を 999 行置き、最後の行を issue と同じ modeline にしたファイル | 3 | 1 つ目は 590.5–608.0 ms、2 つ目は 917.0–1027.6 ms | 2210–2290 MB |

- modeline のない 1 行のファイルでは、ピークの RSS は 50.1–50.3 MB だった (3 回)。
- `sample` で 1 回取ると、`App::flushed` の 370 サンプルのうち 367 が `Renderer::draw` の中にあった。上位は、`frame::build` がセルごとに呼ぶ `Atlas::glyph`、`Ui::hl`、`Ui::cell` だった。1000 万セルを見るので、1 セルあたり約 60 ns で 600 ms になる。
- 10000x1000 の `flush` の `Session::until_flush` は 2.1–3.8 ms だった。nvim の `grid_resize` で、`Ui` が 1000 万セルの grid を作る時間を含む。測ったときの `Ui` のセルは 32 バイトだったので、この grid は 320 MB だった。今のセルは 36 バイトなので、同じ大きさの grid は 360 MB になる。

### 送り直す規則

nvim を golden.py と同じ引数で起動し、80x24 で attach した。`flush` のたびに `nvim_ui_try_resize` を送るかどうかを決める Python のスクリプトで、3 つの規則を比べた。どの規則も、大きさの要求の返事を待っている間は送らない。各条件を 3 回、約 1.5 秒ずつ動かした。

- 受け入れる: 送り直さない。修正前の GUI と同じである。
- 違えば送る: grid の大きさがウィンドウと違えば送る。
- 変わったら送る: grid の大きさが前の `flush` と違い、ウィンドウとも違えば送る。

表の数は、送った `nvim_ui_try_resize` の数である。3 回で数が変わったものは範囲で書いた。

| 条件 | 受け入れる | 違えば送る | 変わったら送る |
|---|---|---|---|
| issue のファイルを起動引数で開く | 0 (10000x1000 のまま) | 1 | 1 |
| issue のファイルを `:e` で開く | 0 (10000x1000 のまま) | 1 | 1 |
| `:e` の後に `:e!` | 0 (10000x1000 のまま) | 2 | 2 |
| `:set columns=300 lines=100` | 0 (300x100 のまま) | 1 | 1 |
| `columns` が 200 より小さければ 200 にする `VimResized` の autocmd を入れ、`:set columns=300` | 0 (300x24 のまま) | 1 | 1 |
| 同じ autocmd を `vim.schedule` で遅らせる | 0 (300x24 のまま) | 2246–2418 | 2163–2304 |
| 1x1 で attach する。nvim は 12x3 にする | 0 | 4511–5192 | 1 |
| 80x2 で attach する。nvim は 80x3 にする。その後に `:set cmdheight=5` | 0 | 6173–6581 | 1 |

- 送り直すと、nvim は grid を 80x24 に戻した。`&columns` と `&lines` も 80 と 24 になった。
- 起動引数で開いたファイルの modeline は、attach の返事の後の最初の `flush` に入っていた。
- 「違えば送る」は、nvim が受け付けない大きさで止まらない。nvim は返事の後に `flush` をもう 1 つ送るので ([D15](#d15-nvim-が決めた大きさでも描く))、その `flush` で大きさがまたウィンドウと違う。
- 「変わったら送る」は、受け付けない大きさで 1 回だけ送った。attach の返事は `grid_resize` より先に届くので、最初の `flush` で送る。nvim は同じ大きさを返すので、その後の `flush` では大きさが変わらない。
- `:set cmdheight=5` では、grid の大きさは変わらなかった。
- `VimResized` の中で `columns` を変えると、grid は 80x24 に戻り、`&columns` だけが 200 になった。
- `vim.schedule` で遅らせると、nvim は返事の後に grid を 200 列にした。どちらの規則でも、送り直しが止まらなかった。

GUI は「変わったら送る」を使う ([nvim が変えた大きさを戻す](spec.md#nvim-が変えた大きさを戻す-r65))。`vim.schedule` の設定で送り直しが止まらないので、送り直す回数に上限を付けた ([送り直す回数](#送り直す回数))。

次の方法は選ばなかった。

- 見えるセルだけを走査する。`frame::build` の時間は減るが、nvim と `Ui` は 10000x1000 の grid を持ち続ける。
- gVim のように、ウィンドウを nvim の大きさに合わせる。開いたファイルの modeline が、ウィンドウを画面いっぱいに広げられるようになる。ウィンドウのフレームは自動保存されるので、広がった大きさが次の起動に残る。
- 「違えば送る」。上の表のとおり、nvim が受け付けない大きさで送り直しが止まらない。

### 修正後の flush

修正後の GUI を、修正前と同じ条件で測った。修正前と修正後は交互に起動した。

| ファイル | 回数 | 10000x1000 の `flush` の `App::flushed` | 80x24 に戻った `flush` の `Session::until_flush` | 同じ `flush` の `App::flushed` | ピークの RSS |
|---|---|---|---|---|---|
| issue のファイル | 7 | 0.004–0.016 ms (14 個) | 5.5–6.1 ms | 4.3–5.1 ms | 377.9–378.2 MB |
| `x` で埋めたファイル | 3 | 0.004–0.009 ms (6 個) | 5.7–6.1 ms | 4.4–4.5 ms | 378.3–379.1 MB |

- GUI は、10000x24 の `flush` で 80x24 を送り直した。10000x1000 の grid は描かなかった。
- 80x24 に戻った `flush` で、最初のフレームを描いた。`App::flushed` は renderer を作る時間を含む。`Session::until_flush` は、10000x1000 から 80x24 への `grid_resize` を含む。
- ピークの RSS は、issue のファイルではほとんど変わらなかった。送り直しの返事が届く前に、`Ui` が nvim の `grid_resize` で 320 MB の grid を作るからである。`x` で埋めたファイルでは、2210–2290 MB から 378.3–379.1 MB に減った。

### 送り直す回数

PR #43 のレビューで、`vim.schedule` の設定では GUI と nvim が大きさを送り合い続けると指摘された。GUI は、送り直すのを 2 回までにした。後に、1 回までにした ([送り直すのは 1 回にする](#送り直すのは-1-回にする))。回数は、起動の `UiAttach`、ウィンドウとフォントから計算した大きさの `TryResize`、`nvim_input`、`nvim_ui_set_focus(true)` を送るたびに 0 に戻す。フォーカスで数え直す理由は、[フォーカスで数え直す](#フォーカスで数え直す) に書いた。[D68](#大きさを送り直す回数) で、`nvim_input_mouse` とドロップを送ったときにも 0 に戻すことにした。

最初の対応では、`nvim_input` では回数を戻さなかった。2 回は、[送り直す規則](#送り直す規則) の表で、同じウィンドウの大きさのまま送り直した数の最大だった (`:e` の後に `:e!`)。この規則では、ウィンドウの大きさを変えずに使い続けると、3 回目に変わった大きさが残る。issue のファイルで `:e!` を 2 回打つと、grid は 10000x1000 のまま残る。issue と同じ状態である。ウィンドウの大きさを変えずに長く使う人は多い。送り合いは `nvim_input` なしで続くので、`nvim_input` を送ったときにも回数を 0 に戻すことにした。

2026-12-01 に、同じマシンと nvim 0.12.6 で、[送り直す規則](#送り直す規則) のスクリプトに規則と条件を足して測った。10 コアの load average は 1.0–1.6 だった。各条件を 3 回、約 1.5 秒ずつ動かした。スクリプトは、`:e` や `:set` のコマンドを、0.5 秒おきに `nvim_input` で送る。表の数は、送った `nvim_ui_try_resize` の数である。3 回で数が変わったものは範囲で書いた。

- 2 回まで送る: 「変わったら送る」に、ウィンドウの大きさを送ってから送り直したのが 2 回より少ないことを足す。
- 入力でも数え直す: 「2 回まで送る」の回数を、`nvim_input` を送ったときにも 0 に戻す。GUI は、[送り直すのは 1 回にする](#送り直すのは-1-回にする) までこの規則を使った。

| 条件 | 変わったら送る | 2 回まで送る | 入力でも数え直す |
|---|---|---|---|
| issue のファイルを起動引数で開く | 1 | 1 | 1 |
| issue のファイルを `:e` で開く | 1 | 1 | 1 |
| `:e` の後に `:e!` | 2 | 2 | 2 |
| `:e` の後に `:e!` を 2 回 | 3 | 2 (10000x1000 のまま) | 3 |
| issue のファイルを起動引数で開き、timer で `:e!` を 2 回実行する | 3 | 2 (10000x1000 のまま) | 2 (10000x1000 のまま) |
| `:set columns=300 lines=100` | 1 | 1 | 1 |
| `columns` が 200 より小さければ 200 にする `VimResized` の autocmd を入れ、`:set columns=300` | 1 | 1 | 1 |
| 同じ autocmd を `vim.schedule` で遅らせる | 2365–2421 | 2 (200x24 のまま) | 2 (200x24 のまま) |
| `vim.schedule` の条件で、`:set columns=300` を 2 回送る | 3121–3145 | 2 (300x24 のまま) | 4 (200x24 のまま) |
| `vim.schedule` の条件の途中で、ウィンドウを 90x24 にする。90x24 を送った後の数 | 2349–2398 | 2 (200x24 のまま) | 2 (200x24 のまま) |
| 同じ autocmd を `vim.defer_fn` で 10 ms 遅らせる | 654–764 | 2 (200x24 のまま) | 2 (200x24 のまま) |
| 同じ autocmd を `vim.defer_fn` で 100 ms 遅らせる | 31–49 | 2 (200x24 のまま) | 2 (200x24 のまま) |
| 1x1 で attach する。nvim は 12x3 にする | 1 | 1 | 1 |
| 80x2 で attach する。nvim は 80x3 にする。その後に `:set cmdheight=5` | 1 | 1 | 1 |

- 「入力でも数え直す」は、autocmd を遅らせた条件と timer の条件のほかは、「変わったら送る」と同じ数を送り、同じ大きさで終わった。
- `:e!` を 2 回すると、「2 回まで送る」は 2 回目の `:e!` を戻さなかった。grid は 10000x1000 のまま残った。「入力でも数え直す」は `:e!` のたびに送り直し、grid は 80x24 に戻った。
- timer の条件には `nvim_input` がないので、どちらの規則も 2 回目の `:e!` を戻さなかった。grid は 10000x1000 のまま残った。GUI は、この変化と autocmd の送り合いを、送り直した回数でしか見分けられない。
- autocmd を遅らせた条件では、どちらの規則も 2 回送った後は送らなかった。grid と `&columns` は 200 列のまま残った。修正前の GUI でも、この設定では grid がウィンドウより広いまま残る。
- `:set columns=300` を 2 回送ると、「入力でも数え直す」は 2 回目の後にまた 2 回送り、200 列で止まった。この設定では、大きさを変えるコマンドを打つたびに、GUI は 2 回送り直す。
- ウィンドウを 90x24 にすると、GUI は 90x24 を送り、その後にまた 2 回送り直した。
- 「入力でも数え直す」で、回数を 0 に戻してから 2 回目を送ったのは、autocmd を遅らせた条件と timer の条件だけだった。timer の条件では、起動の modeline と 1 回目の `:e!` で 2 回を使った。上限は 2 回のままにした。
- 返事の後の `flush` の並びは、条件で違った。`vim.schedule` の条件では、返事の直後の `flush` で grid が 200 列になった。`:e!` の条件では、返事の後に 80x24 のままの `flush` が届き、その後に modeline の大きさが届いた。

次の方法は選ばなかった。

- 返事の後に grid がウィンドウの大きさの `flush` が届いたら、送り直せる回数を 1 回に戻す。`:e` の後に `:e!` を 2 回する条件では 3 回送り、grid は 80x24 に戻った。`vim.schedule` の条件では 1 回で止まった。`vim.defer_fn` で遅らせた条件では、返事の後の `flush` と遅らせた `columns` の変更のどちらが先に届くかが、回ごとに変わった。止まるまでに送った数は、10 ms で 3–27、100 ms で 7–9 だった。どの条件も、最初の対応のときに 3 回ずつ測った。そのときの 10 コアの load average は 2.4–3.3 だった。送り合いがいつ止まるかが、nvim の中の順番で決まる。

### フォーカスで数え直す

issue #47 で、フォーカスが戻ったときに nvim が読み直したファイルの modeline で大きさが変わると、GUI が 3 回目から戻さないと報告された。nvim 0.12.6 は、ウィンドウがフォーカスを得ると、ディスクで変わったファイルを確かめる。nvim 0.13.0 も、フォーカスを得たときに確かめる。ただし、0.13.0 は、監視しているファイルをフォーカスを待たずに読み直す ([ファイルの監視で読み直す](#ファイルの監視で読み直す))。`autoread` は既定で有効なので、変更のないバッファはそのまま読み直す。読み直したファイルの modeline は、grid の大きさを変える。人は nvim に何も打たずに、ほかのアプリとの間を行き来できる。`nvim_input` で数え直すだけでは、この行き来の 3 回目の大きさが残る。そこで、`nvim_ui_set_focus(true)` を送ったときにも回数を 0 に戻すことにした。

2026-12-01 に、nvim 0.12.6 で、一時的な接続テストを条件を変えて動かした。nvim は `--clean -n -i NONE` で起動し、40x8 で attach した。テストは、開いたファイルを `# vim: set columns=300 lines=100 :` の行を含む内容に書き換え、更新時刻も変える。その後に、`nvim_ui_set_focus(false)`、`nvim_ui_set_focus(true)` の順に送る。これを 3 回繰り返す。各条件を、修正前の GUI と、フォーカスで数え直す修正後の GUI で 3 回ずつ動かした。10 コアの load average は 1.1–1.4 だった。

| 条件 | 修正前 | 修正後 |
|---|---|---|
| `statusline=%f`。`nvim_ui_set_focus(true)` の前に 2.1 秒待つ | 3 回とも、3 回目の大きさを戻さなかった | 3 回とも、3 回すべて 40x8 に戻った |
| 既定の `statusline`。2.1 秒待つ | 3 回とも、2 回目は読み直さなかった | 3 回とも、2 回目は読み直さなかった |
| `statusline=%f`。待たない | 3 回とも、2 回目は読み直さなかった | 3 回とも、2 回目は読み直さなかった |

- 修正前の GUI は、1 回目と 2 回目の大きさを戻し、2 回を使い切った。3 回目の 300x8 の `flush` では送り直さなかった。
- 既定の `statusline` は Lua の関数を呼ぶ。modeline で大きさが変わると、nvim は E12 と E117 を表示し、「Press ENTER」で止まった。止まっている間は、2 回目のフォーカスでも読み直さなかった。`statusline=%f` では、E12 も E117 も表示しなかった。
- 既定の `statusline` では、人がキーを打つまで次の読み直しが起きない。キーは `nvim_input` で送るので、回数はそこで 0 に戻る。この条件では、修正前の GUI でも 3 回目の大きさは残らない。
- nvim 0.12.6 の `do_autocmd_focusgained` は、前にファイルを確かめてから 2000 ms たつまで、フォーカスを得てもファイルを確かめない。待たない条件では、2 回目のフォーカスで読み直さなかった。
- 待たない条件と既定の `statusline` の条件の結果は、nvim の動きで決まる。修正前と修正後で同じだった。修正前の GUI では、2 回目の後の画面を記録して確かめた。
- `vim.schedule` の送り合いは、フォーカスの変化なしに続く。フォーカスで数え直しても、送り合いは 2 回で止まる ([送り直す回数](#送り直す回数) の接続テスト)。
- `nvim_ui_set_focus(false)` では数え直さない。フォーカスを失ったことは、人が GUI のウィンドウで何かをしたことを示さない。
- コミットした接続テスト `sends_the_window_size_again_after_each_focus_gain` は、ファイルの読み直しを使わない。`nvim_command` で回数を使い切った後に、`Session::set_focus` で回数が戻ることを確かめる。読み直しを使う形では、2.1 秒の待ちが 3 回あるので、app の単体テスト全体が 0.29–0.34 s から 6.49–6.54 s に延びた。debug ビルドで、各 2 回測った。

### ファイルの監視で読み直す

nvim 0.13.0 は、`autoread` のバッファのファイルを、OS のファイル監視で見張る ([runtime/lua/nvim/autoread.lua](https://github.com/neovim/neovim/blob/v0.13.0/runtime/lua/nvim/autoread.lua))。

- ファイルが変わると、100 ms 後に `vim.schedule` の中で `:checktime` を実行する。フォーカスは待たない。
- 監視は `runtime/plugin/autoread.lua` が始める。`--clean` でも組み込みの plugin は読み込まれるので、この監視は既定で働く。
- `g:loaded_autoread` が設定されていると、監視は始まらない。
- フォーカスを得たときに確かめる処理も、0.13.0 の `src/nvim/autocmd.c` の `do_autocmd_focusgained` に残っている。

2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で確かめた。nvim は、Homebrew の 0.13.0 と、公式の release の 0.12.7 (macOS arm64) である。測っている間に 2 回見た 1 分間の load average は、3.0 と 3.9 だった。

- nvim は、`tools/golden/golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、40x8 で attach した。
- 開いたファイルを、ほかのプロセスが、`# vim: set columns=300 lines=100 :` の行を含む内容に 3 回書き換えた。書き換えの間は約 1.3 秒あけた。`nvim_input` もフォーカスの変化も送らなかった。
- 送り直す規則は、`Session::follow_window` と同じ規則を Python で書いた一時的なスクリプトで動かした。上限は、そのときの 2 回である。スクリプトはコミットしていない。
- 各条件 3 回である。

| 条件 | 0.12.7 | 0.13.0 |
|---|---|---|
| 既定の `statusline` | 3 回とも、読み直さなかった | 3 回とも、1 回目と 2 回目は 40x8 に戻り、3 回目の 300x100 が残った |
| `statusline=%f` | 3 回とも、読み直さなかった | 3 回とも、1 回目と 2 回目は 40x8 に戻り、3 回目の 300x100 が残った |
| `--cmd` で `g:loaded_autoread` を 1 にし、`statusline=%f` にする。書き換えるたびに `nvim_ui_set_focus(false)`、`nvim_ui_set_focus(true)` の順に送る。書き換えの間は約 2.5 秒 | 測っていない | 3 回とも、3 回すべて 40x8 に戻った |

- 0.13.0 は、書き換えてから約 0.1 秒で読み直した。
- 0.13.0 の既定の `statusline` の条件は、本物の `Session` を動かす一時的な接続テストでも 3 回確かめた。結果は同じだった。
- 3 回目の 300x100 は、その後に `<Esc>` を `Input` で送っても、フォーカスを移し直しても残った。ウィンドウを 41x8 にすると、grid も 41x8 になった。スクリプトの 6 回と接続テストの 3 回で、どれも同じだった。
- 既定の `statusline` では、読み直すたびに、`autoread: :checktime failed for buffer 1: Vim:E12: ...` のメッセージが 1 つ出た。「Press ENTER」では止まらなかった。
- 監視を止めた 0.13.0 で、既定の `statusline` のままフォーカスで読み直すと、nvim は E12 と E117 を続けて出し、`-- More --` で止まった。`nvim_get_mode` は、3 回とも `rm` と `blocking` を返した。
- `-- More --` で止まっている間に `TryResize` を送ると、nvim は 8.1–48.5 MB の redraw を送った (5 回)。そのうち接続テストの 3 回では、grid は 40x8 に戻らなかった。`TryResize` を送らなければ、redraw は 1924 バイトで止まった (2 回)。GUI より遅く読む Python のスクリプトでは、nvim が `stream write failed: not enough memory` を log に書き、チャンネルを閉じた (3 回)。原因は調べていない。

GUI が読み直しを知るフックも、同じスクリプトで試した。autocmd が `rpcnotify` で通知を送り、スクリプトは通知を受け取ったら回数を 0 に戻す。各条件 3 回である。

| autocmd | 既定の `statusline` | `statusline=%f` |
|---|---|---|
| `FileChangedShellPost` | 3 回とも起きず、3 回目の 300x100 が残った | 3 回とも、3 回すべて 40x8 に戻った |
| `BufReadPost` | 5 回書き換え、3 回とも 5 回すべて 40x8 に戻った | 5 回書き換え、3 回とも 5 回すべて 40x8 に戻った |

- `statusline=%f` の `FileChangedShellPost` は、大きさが変わった `flush` の後に届いた。3 回目の大きさを戻せたのは、2 回目の読み直しの通知で回数が戻っていたからである。
- modeline のない内容に書き換えると、既定の `statusline` でも `FileChangedShellPost` は起きた (1 回)。
- `BufReadPost` は、modeline を適用する前に起きる。通知は、大きさが変わった `flush` より前に届いた。

GUI は回数の規則を変えず、この制限を spec.md に書く ([nvim が変えた大きさを戻す](spec.md#nvim-が変えた大きさを戻す-r65))。

- `FileChangedShellPost` では直らない。既定の `statusline` では起きず、起きても大きさが変わった後に届く。
- `BufReadPost` のフックなら直る。その代わり、フックは、cmdline の種類のほかに、nvim がファイルを読むたびに通知を送ることになる。
- `nested` のない autocmd の中で読んだファイルでは、フックの `BufReadPost` は起きない。Vim の autocmd は、`nested` がなければ、中のコマンドが起こすイベントを起こさないからである。cmdline の種類と同じ制限が増える ([cmdline の種類](spec.md#cmdline-の種類))。
- フックの中身は、ゴールデンのすべてのシナリオの `00.sent.msgpack` に入る。フックを変えると、21 のシナリオをすべて記録し直すことになる。
- 残る場面は、`columns` か `lines` を変える modeline のあるファイルを、ほかのツールが 3 回書き換え、その間に人が何も打たず、フォーカスも移さなかったときだけである。ウィンドウの大きさを変えれば、grid は戻る。
- [philosophy.md の原則](philosophy.md#原則) の 5 に合わせ、実際に困る場面に出会ったら、フックを検討し直す。
- `SetFocus(true)` で数え直す規則は残す。0.13.0 でも、監視していないファイルは、フォーカスを得たときに読み直すからである。

### 送り直すのは 1 回にする

2026-12-11 に、送り直すのを 1 回までにした。GUI は、送り直した回数を数えない。起動の `UiAttach`、ウィンドウとフォントから計算した大きさの `TryResize`、`nvim_input`、`nvim_ui_set_focus(true)` のどれかを送った後に、1 回だけ送り直す。

- 2 回という上限は、`nvim_input` で数え直す前の規則から来ていた。その規則で、同じウィンドウの大きさのまま送り直した数の最大が 2 回だった ([送り直す回数](#送り直す回数))。
- `nvim_input` で数え直すようにした後は、2 回目の送り直しは、人が何もしない間に nvim が大きさを 2 回変えたときにしか使われない。
- 0.12.6 の表で、数え直した後に 2 回目を送ったのは、autocmd を遅らせた条件と timer の条件だけだった。autocmd の条件では、2 回目の送り直しも打ち消された。timer の条件では、2 回目の送り直しの後に、また大きさが変わって残った。
- 1 回なら、規則を「人が何かするたびに、nvim が変えた大きさを 1 回戻す」と言える。2 回には、そう言える理由がなかった。

同じ日に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で、[送り直す回数](#送り直す回数) の表の条件を、上限が 2 回の規則と 1 回の規則で測った。測り始めと測り終わりの 1 分間の load average は、1.20 と 2.86 だった。

- nvim は、`tools/golden/golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、80x24 で attach した。
- 送り直す規則は、`Session::follow_window` と同じ規則を Python で書いた一時的なスクリプトで動かした。上限は引数で変える。回数は、`nvim_ui_attach`、ウィンドウの大きさの `nvim_ui_try_resize`、`nvim_input` を送るたびに戻す。スクリプトはコミットしていない。
- コマンドは、0.5 秒おきに `nvim_input` で送った。最後に送ってから 1.5 秒待った。
- 最後の条件では、`:e` で開いた modeline のないファイルを、ほかのプロセスが `# vim: set columns=300 lines=100 :` の行を含む内容に 3 回書き換えた。書き換えの間は約 1.3 秒あけた。
- 各条件を、2 つの規則で交互に 3 回ずつ動かした。どの条件でも、3 回とも同じ数を送り、同じ大きさで終わった。
- 表の数は、送った `nvim_ui_try_resize` の数である。

| 条件 | 2 回まで送る | 1 回まで送る |
|---|---|---|
| issue のファイルを起動引数で開く | 1 | 1 |
| issue のファイルを `:e` で開く | 1 | 1 |
| `:e` の後に `:e!` | 2 | 2 |
| `:e` の後に `:e!` を 2 回 | 3 | 3 |
| issue のファイルを起動引数で開き、timer で `:e!` を 2 回実行する | 2 (10000x1000 のまま) | 1 (10000x1000 のまま) |
| `:set columns=300 lines=100` | 1 | 1 |
| `columns` が 200 より小さければ 200 にする `VimResized` の autocmd を入れ、`:set columns=300` | 1 | 1 |
| 同じ autocmd を `vim.schedule` で遅らせる | 2 (200x24 のまま) | 1 (200x24 のまま) |
| `vim.schedule` の条件で、`:set columns=300` を 2 回送る | 4 (200x24 のまま) | 2 (200x24 のまま) |
| `vim.schedule` の条件の途中で、ウィンドウを 90x24 にする。90x24 を送った後の数 | 2 (200x24 のまま) | 1 (200x24 のまま) |
| 同じ autocmd を `vim.defer_fn` で 10 ms 遅らせる | 2 (200x24 のまま) | 1 (200x24 のまま) |
| 同じ autocmd を `vim.defer_fn` で 100 ms 遅らせる | 2 (200x24 のまま) | 1 (200x24 のまま) |
| 1x1 で attach する。nvim は 12x3 にする | 1 | 1 |
| 80x2 で attach する。nvim は 80x3 にする。その後に `:set cmdheight=5` | 1 | 1 |
| `:e` で開いたファイルを、ほかのプロセスが 3 回書き換える | 2 (3 回目の 300x100 のまま) | 1 (2 回目の 300x100 のまま) |

- 2 回まで送る規則は、どの条件でも、0.12.6 の表の「入力でも数え直す」と同じ数を送り、同じ大きさで終わった。
- 2 つの規則が違ったのは、autocmd を遅らせた条件、timer の条件、ファイルを書き換える条件だけだった。
- autocmd を遅らせた条件では、1 回まで送る規則でも送り合いは止まった。grid は、どちらの規則でも 200 列のまま残った。
- timer の条件では、どちらの規則でも 10000x1000 が残った。1 回まで送る規則は、起動の modeline で送り直したので、1 回目の `:e!` から戻さなかった。
- ファイルを書き換える条件では、2 回まで送る規則は 3 回目の大きさを、1 回まで送る規則は 2 回目の大きさを戻さなかった。[ファイルの監視で読み直す](#ファイルの監視で読み直す) で書いた制限は、3 回目から 2 回目に広がる。
- 人が打ったコマンドで大きさが変わる条件では、2 つの規則は同じ数を送り、80x24 に戻った。

1 回にして新しく戻さなくなるのは、人が何も打たず、フォーカスも移さず、ウィンドウの大きさも変えない間に、nvim が大きさを 2 回変えたときの 2 回目である。

- 表の条件では、`columns` か `lines` を変える modeline のあるファイルを、nvim が人の操作なしに読み直したときに起きた。
- 残った大きさは、ウィンドウの大きさを変えれば戻る ([nvim が変えた大きさを戻す](spec.md#nvim-が変えた大きさを戻す-r65))。

### 戻した後も残るメモリ

2026-12-12 のレビューで、modeline が grid を大きくすると、GUI は送り直す前に大きな grid を作ると指摘された。[修正後の flush](#修正後の-flush) のピークの RSS と同じことである。grid を戻した後に、そのメモリが OS に返るかを確かめた。

2026-12-12 に、Apple M2 Pro、macOS 27.0.1、rustc 1.95.0、Homebrew の nvim 0.13.0 で測った。測った後に 2 回見た load average は、1.81 と 2.72 だった。

- `crates/app` の `Session` の接続テストに、一時的なテストを足した。テストはコミットしていない。
- nvim は `--clean -n -i NONE` で起動し、80x24 で attach した。テストは `:set columns=10000 lines=1000` を `nvim_input` で送り、GUI が送り直して grid が 80x24 に戻るのを待った。
- テストのプロセスの phys_footprint を、`proc_pid_rusage` の `ri_phys_footprint` で読んだ。release ビルドで 3 回動かした。

| 時点 | phys_footprint |
|---|---|
| 80x24 の最初の `flush` の後 | 2.4 MiB |
| 10000x1000 の `flush` の後 | 354.2〜354.3 MiB |
| 80x24 に戻って 1 秒後 | 354.3 MiB |

- 10000x1000 の grid は、36 バイトのセルが 1000 万個で、343 MiB である。
- grid を手放しても、malloc はその領域を OS に返さなかった。core の `Ui` に `grid_resize` を渡すだけの一時的な example でも同じだった。80x24 に戻った後の `vmmap --summary` には、343.3 MiB の `Malloc Large (empty)` が resident と dirty のまま残った (1 回)。[D63](#d63-画素を描く-bitmap-はcoregraphics-に確保させる) の画素の配列と同じである。
- 同じ example で、`malloc_zone_pressure_relief(NULL, 0)` は 0 バイトを返し、phys_footprint は変わらなかった (3 回)。
- 同じ example で、10000x1000 と 80x24 をさらに 2 回繰り返しても、phys_footprint は 344.8〜344.9 MiB のままだった (3 回)。malloc は、残した領域を使い直す。
- nvim 0.13.0 は、`columns` を 10000 まで、`lines` を 1000 までに切る。`--headless` で `:set columns=100000 lines=100000` を実行すると、`&columns` は 10000、`&lines` は 1000 になった (1 回)。そのため、残るメモリは 343 MiB を超えない。

GUI は、grid のセルの数に上限を付けない。

- 上限は、どのウィンドウとフォントの grid よりも大きくなければならない。`guifont` の `hN` は小さくできるので、上限はウィンドウの大きさで決まる。core の `Ui` はウィンドウの大きさを知らないので、上限を付けるには、ウィンドウの大きさを `Ui` に渡す API が要る。
- 残るのは、極端な大きさの modeline のあるファイルを開いた後の、343 MiB までのメモリである。[philosophy.md の原則](philosophy.md#原則) の 5 に合わせ、実際に困る場面に出会ったら検討し直す。

## D31 キーが 65536 個以上あれば、描かない新しいキーは覚えない

GitHub issue #20 で、atlas の cache が際限なく増えると報告があった。インクのない文字は、atlas を使わず、描かないものとしてキーだけを覚える。atlas が一杯にならないので、cache は空にならない。nvim は `" \u{e0041}\u{e0042}\u{e0043}"` のような文字列を 1 つのセルに入れるので、キーの種類には実質的な上限がない。

そこで、覚えているキーの数が上限に達したら、描かない新しいキーは覚えず、atlas が一杯になったときと同じ手順で空にする。上限は、普通の使い方では atlas より先に達しない数にする。

2026-12-01 に、atlas が一杯になるまでに入る形の数を数えた。CJK 統合漢字を U+4E00 から順に 1 文字ずつ入れ、続けてハングル音節、CJK 統合漢字拡張 A、拡張 B の順に入れた。Menlo にない文字なので、CoreText が選んだフォントで描く。

| フォント | 表示倍率 | 一杯になるまでに入った形 |
|---|---|---|
| Menlo 12 | 1 | 17892 |
| Menlo 12 | 2 | 6080 |
| Menlo 9 | 2 | 9640 |
| Menlo 6 | 1 | 48370 |

- 3 回数え、3 回とも同じ数だった。Apple M2 Pro、macOS 27.0.1 で数えた。nvim は使っていない。
- 上限は、48370 より大きい 2 の累乗の 65536 にした。6 ポイントの Menlo でも、漢字なら atlas が先に一杯になる。
- 上限まで覚えた cache は、10 MB 前後と見積もった (推測)。表の 1 件は `size_of` で 64 バイトだった。これに表の空きと、キーの文字列の 16〜48 バイトを足して見積もった。
- 形を atlas に入れたキーは、上限を超えても覚える。このキーの数は atlas の広さで限られるので、際限なく増えることはない。
- 形を atlas に入れるキーまで上限で断ると、インクのない文字の後に続く文字を描けないことがある。インクのない文字が 65536 種類より多くあるフレームでは、作り直しても同じキーで上限に達するからである。
- 描かない新しいキーで上限に達したときは、atlas が一杯になったときと同じ手順を踏む。そのため、描き方の手順は増えない。

## D32 msgpack の配列と map は 64 段まで読む

GitHub issue #15 で、nvim が深く入れ子になった値を送ると、GUI が stack overflow で abort すると報告があった。

`rpc::Decoder` は、値を再帰で組み立てる。`Value` の drop も再帰である。どちらも、入れ子の 1 段ごとに stack を使う。

2026-12-01 に、修正前のコードで確かめた。Apple M2 Pro、macOS 27.0.1、rustc 1.95.0、nvim 0.12.6 である。

- issue の Vimscript で、空のリストを 100,000 回包んだリストを `rpcnotify` で送らせた。受け手は、`--clean -n -i NONE` の nvim に UI として attach し、届いたメッセージを main スレッドで `rpc::Decoder` と `Ui::handle` に渡す probe である。debug ビルドでも release ビルドでも、probe は stack overflow で終了コード 134 になった。各 1 回である。
- 8 MiB の stack のスレッドで、落ちる深さを二分探索した。8 MiB は、この Mac の main スレッドの stack の大きさである。値は、通知の params に入れたリストである。深さは、通知の一番外の配列から数えた段数である。各ビルドで 3 回探し、3 回とも同じ結果だった。

| ビルド | 通った深さ | 落ちた深さ | 1 段あたりの stack |
|---|---|---|---|
| debug | 6,032 段 | 6,033 段 | 約 1.4 KB |
| release | 29,165 段 | 29,166 段 | 約 290 B |

1 段あたりの stack は、8 MiB を落ちた深さで割った値である。

nvim が送れる深さは、送り手で違う。

- nvim 自身が送り、GUI が読むメッセージは浅い。golden の記録の 11 シナリオ、58 ファイル、198 個のメッセージを数えた。最も深いのは `GetApiInfo` の返事の 7 段で、redraw の通知は 6 段までだった。
- Lua の `vim.rpcnotify` は、3,995 段の表まで送れた。3,996 段の表は E1502 で止まった。3 回とも同じだった。
- Vimscript のリストは、上の 100,000 回包んだものも送れた。
- 深い値を送れるのはプラグインだけである。GUI は、redraw と `neovim_gui_cmdtype` の通知と、自分が送った要求の返事と、nvim から届いた要求しか読まない。nvim から届く要求は、プラグインが `rpcrequest` で送ったものである。

`rpc::Decoder` は、配列と map を 64 段まで読み、65 段目の配列と map を `Nil` にする。

- 64 段は、GUI が読むメッセージの 7 段の 9 倍ある。
- 64 段の stack は、上の表から debug ビルドでも約 90 KB である。main の 8 MiB にも、テストのスレッドの 2 MiB にも収まる。`Head::read` を inline した後の debug ビルドでは、160 KiB で足りる ([header の読み取りを inline した後](#header-の読み取りを-inline-した後))。
- `Decoder` が作る値が 64 段で止まるので、`Value` の drop も 64 段で止まる。drop を反復に書き換える必要はない。
- メッセージを丸ごと捨てると、深い値を引数に持つ要求は `Message::Request` として届かない。深いところだけを `Nil` にすれば、要求として届く。
- 値の終わりを探す scan は、もともと再帰しない。

修正後、同じ probe は、debug ビルドでも release ビルドでも、100,000 回包んだリストを受けて終了コード 0 で終わった。各ビルドで 3 回とも同じだった。8 MiB のスレッドは、通知の中で 10,000,000 回包んだリストも読んだ。こちらは各ビルドで 1 回である。

### header の読み取りを inline した後

2026-12-02 に、msgpack の header を読む `Head::read` に `#[inline(always)]` を付けた。`rpc::Decoder` は、値ごとに header を 2 回読む。値の終わりを探す scan で 1 回、値を組み立てる decode で 1 回である。

inline の前と後で、decode の時間を測った。Apple M2 Pro、macOS 27.0.1、rustc 1.95.0、release ビルドである。入力は、nvim 0.12.6 を `--embed --clean -n -i NONE` で起動し、200x60 で `<C-l>` を 50 回送って記録したバイト列である。nvim は、`syntax on` で 1902 行の Rust のファイルを開いていた。同じマシンでほかの作業が動いていて、load average は 10 から 13 だった。

- 前と後のプロセスを交互に 20 組走らせた。各プロセスは、記録の全体を 41 回 decode し、その中央値を出す。
- 前は 3983 µs (3949–4126 µs)、後は 3345 µs (3334–3460 µs) だった。20 組の中央値と範囲である。
- 組ごとの後と前の比は、0.84 (0.82–0.87) だった。
- 1 回の描き直しでは、約 13 µs の差である。フレームの時間には見えない。
- `#[inline]` では変わらなかった。同じ記録の 3 組で、比は 0.98 から 1.00 だった。このときの load average は 7.5 から 7.7 だった。

debug ビルドでは、decode の 1 段あたりの stack が増えた。64 段を超えて配列を包んだ通知を、`rpc::Decoder` で読んで捨てるスレッドを作り、落ちない stack の大きさを 16 KiB 刻みで探した。nvim は使っていない。各 3 回探し、3 回とも同じだった。

| ビルド | inline の前 | inline の後 |
|---|---|---|
| debug | 96 KiB | 160 KiB |
| release | 16 KiB | 16 KiB |

16 KiB は、このマシンでスレッドに指定できる stack の下限である。

### D54 の後

[D54](#d54-メッセージは届いたバイト列の上で読む) で、`rpc::Decoder` は値の木を作らなくなった。値の終わりを探す scan も、`ValueRef` が値を読み飛ばすのも、再帰しない。そのため、64 段の上限はなくした。

## D33 GUI のチャンネルの種類は msgpack-rpc にする

GitHub issue #16 で、プラグインが `rpcrequest` を GUI のチャンネルに送ると、nvim がキーを受け付けなくなると報告があった。GUI は、nvim から届いた要求に、どれにもエラーで返事をする ([メッセージの形](spec.md#メッセージの形-r23))。返事をするだけでは足りない。要求が重なると、返事の順によっては nvim が終了する。

nvim は、要求への返事を待つ間も、GUI から届いた要求を処理する。その処理の中でプラグインがまた `rpcrequest` を送ると、要求が重なる。nvim は、返事を待つ要求ごとに frame を call stack に積む。内側の frame は、待ちのループを抜けた後に call stack から外れる ([channel.c の 160–162 行目](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/msgpack_rpc/channel.c#L160-L162))。

返事を frame と照合するのは、nvim 0.12.6 の [`src/nvim/msgpack_rpc/channel.c` の 260–262 行目](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/msgpack_rpc/channel.c#L260-L262) である。

```c
ChannelCallFrame *frame = channel->rpc.client_type == kClientTypeMsgpackRpc
                          ? find_call_frame(&channel->rpc, p->request_id)
                          : kv_last(channel->rpc.call_stack);
```

- チャンネルの種類が `msgpack-rpc` なら、`find_call_frame` が call stack のすべての frame から msgid で探す。
- ほかの種類なら、call stack の最後の frame だけと比べる。
- msgid が合わなければ、nvim は `chan_close_on_err` でチャンネルを閉じる。下の probe では、nvim は終了コード 1 で終わった。
- 1 回の読み取りに 2 つの返事があると、nvim は内側の返事の直後に外側の返事を照合する。このとき、内側の frame はまだ call stack の最後にある。
- チャンネルの種類は、`nvim_set_client_info` の `type` で決まる ([658–674 行目](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/msgpack_rpc/channel.c#L658-L674))。
- C のソースで、チャンネルの種類によって動きが変わるのは、この照合だけである。種類は、`nvim_get_chan_info` の `client` にも出る。

2026-12-01 に、重なった 2 つの要求に返事をして、nvim が生きているかを probe で確かめた。条件は次のとおりである。

- Apple M2 Pro (Mac14,12)、macOS 27.0.1、nvim 0.12.6 で試した。
- probe は Python のスクリプトである。`nvim --embed --clean -n -i NONE` を起動し、40x8 で UI として attach する。probe はコミットしていない。
- probe は、`nvim_command` で `call rpcrequest(chan, 'a')` を送り、続けて `'b'` を送る同じ形の要求を送る。nvim は `a` への返事を待つ間に 2 つ目を処理するので、`b` は `a` の中に重なる。
- 返事を書いた後に、`nvim_eval('1+1')` を送る。3 秒以内に 2 が返れば、生きていたとする。生きていなかった回は、どれも nvim が終了コード 1 で終わっていた。
- 同じ表を 2 回取った。各行 5 回である。1 回目は load average を記録していない。2 回目の load average は 1.4 から 1.6 だった。

| チャンネルの種類 | 返事 | 生きていた回数 (1 回目) | 生きていた回数 (2 回目) |
|---|---|---|---|
| 既定 | 届いた順に、1 回の書き込みで | 0 / 5 | 0 / 5 |
| 既定 | 届いた順に、2 回の書き込みで | 0 / 5 | 0 / 5 |
| 既定 | 後に届いた要求から、1 回の書き込みで | 0 / 5 | 0 / 5 |
| 既定 | 後に届いた要求から、続けて 2 回の書き込みで | 1 / 5 | 0 / 5 |
| 既定 | 後に届いた要求から、200 ms 空けて 2 回の書き込みで | 5 / 5 | 5 / 5 |
| 既定 | `b` を読む前に `a` へ | 0 / 5 | 0 / 5 |
| `msgpack-rpc` | 届いた順に、1 回の書き込みで | 5 / 5 | 5 / 5 |
| `msgpack-rpc` | 届いた順に、2 回の書き込みで | 5 / 5 | 5 / 5 |
| `msgpack-rpc` | `b` を読む前に `a` へ | 5 / 5 | 5 / 5 |

- `msgpack-rpc` の行では、probe は attach の後に `nvim_set_client_info("probe", {}, "msgpack-rpc", {}, {})` を送った。
- 「`b` を読む前に `a` へ」の行では、probe は `a` を読んだ後に 2 つ目の要求を書き、300 ms 読まずに待つ。それから `a` に返事をする。nvim はその間に `b` を送っている。GUI は、返事を書く時点で、nvim が内側の要求を送ったかどうかを知りようがない。
- 「後に届いた要求から、続けて 2 回の書き込みで」は、もう 20 回続けて試した。生きていたのは 1 回だった。load average は 1.4 から 1.5 だった。nvim が 2 つの返事を別々の読み取りで読むかどうかで決まると見ている (推測)。

GUI の `nvim_takes_input_after_two_nested_requests_to_the_gui` は、同じ重なりを `Session` で作る ([接続テスト](testing.md#cratesapp-の接続テスト))。

- b72ed27 の GUI は、種類を変えずに届いた順に返事をする。4 回とも、nvim が終了して失敗した。
- 後に届いた要求から返事をする使い捨ての版では、20 回中 1 回だけ通った。
- 9251642 の GUI では、20 回とも通った。load average は 1.3 だった。
- b72ed27 の 4 回と使い捨ての版の 20 回は、load average を記録していない。

GUI は、起動時の最初の要求で `nvim_set_client_info("neovim-gui", {}, "msgpack-rpc", {}, {})` を送る。要求には、届いた順に返事をする。

後に、印の約束を知らせるために、`attributes` に `neovim_gui_scale` を入れることにした ([D51](#d51-プラグインは約束を-client-info-の属性で確かめる))。

次の案は採らなかった。

- 種類を変えずに、届いた順に返事をする。表の 1 行目と 2 行目のとおり、nvim は毎回終了した。
- 後に届いた要求から返事をする。nvim 0.12.6 の `nvim_set_client_info` の説明は、`remote` の種類のクライアントに、返事を要求の逆の順で返すよう求めている。それでも、nvim が 2 つの返事を 1 回の読み取りで読めば、終了する。GUI は、nvim の読み取りの区切りを決められない。
- 後に届いた要求から、間を空けて返事をする。200 ms 空けると、5 回とも生きていた。ただし、空ける長さは nvim の速さに頼る。GUI が `b` を読む前に `a` へ返事をすると、間を空けても内側の frame が最後にある。
- 種類を `ui` にする。`ui` は GUI を表す種類である。ただし、返事の照合は既定と同じで、最後の frame だけと比べる。ソースで確かめただけで、probe では試していない。

`nvim_get_chan_info` の `client.type` は `msgpack-rpc` になり、`ui` ではない。プラグインは、GUI のチャンネルを `nvim_list_uis()` の `chan` で知ることができる。

## D34 nvim との pipe は shell の fd 3 と fd 4 で渡す

GitHub issue #48 で、login shell が UTF-8 の非 ASCII 文字を stdout に書くと、GUI が nvim のメッセージを読めなくなると報告があった。たとえば、`.zprofile` が `echo 'ようこそ'` を実行する場合である。

以前の GUI は、`$SHELL -lc 'exec nvim --embed …'` の stdin と stdout を、そのまま nvim との pipe にしていた。login shell が nvim を `exec` する前に stdout に書いたバイト列も、nvim の stdout と同じ pipe に届いた。ASCII の 0x00〜0x7f は msgpack の正の fixint なので、`rpc::Decoder` は 1 バイトずつ読み捨てる。UTF-8 の先頭バイトと継続バイトには、fixmap (0x80〜0x8f)、fixarray (0x90〜0x9f)、fixstr (0xa0〜0xbf) が含まれる。`rpc::Decoder` はそれを入れ物の始まりとして読み、後に届いた nvim のメッセージを中身として取り込む。shell の stdin も、GUI が要求を書く pipe だった。そのため、stdin を読む設定は、GUI が nvim に送った要求を読むことになる。

2026-12-01 に、修正前と修正後の GUI を同じ条件で起動した。条件は次のとおりである。

- Apple M2 Pro (Mac14,12)、macOS 27.0.1、zsh 5.9、nvim 0.12.6 で、debug ビルドを使った。
- GUI は、`crates/app/tests/login_shell.rs` の実行ファイルの子プロセスとして、`run_inactive` で動かした。修正前の実行ファイルは、このテストを足した後、修正の前にビルドした。
- `HOME` と `ZDOTDIR` を一時ディレクトリにし、`.zprofile` に表の行を書いた。`SHELL` は `/bin/zsh` である。
- nvim は `--clean -n -i NONE` で起動し、`-c` で印のファイルを書いてから、`qa!` で終えた。
- 5 秒で終わらない GUI は kill した。
- 各行 10 回試した。load average は 1.1 から 1.8 だった。

| `.zprofile` | 修正前の終了コード | 修正後の終了コード |
|---|---|---|
| なし | 10 回とも 0 | 10 回とも 0 |
| `echo 'Welcome'` | 10 回とも 0 | 10 回とも 0 |
| `echo 'ようこそ'` | 10 回とも 1 | 10 回とも 0 |
| `echo 'こんにちは、世界'` | 10 回とも 1 | 10 回とも 0 |
| `echo '✓ ready'` | 10 回とも 1 | 10 回とも 0 |
| `read -r _` | 10 回とも 5 秒で終わらない | 10 回とも 0 |

- 修正前に 1 で終わった回でも、nvim は印のファイルを書いていた。GUI は `GetApiInfo` の返事を読めず、nvim が返事をする前に終わったと標準エラーに書いた。
- 修正前の `read -r _` では、nvim は印のファイルを書かなかった。nvim は `nvim_ui_attach` を受け取るまで `-c` を実行しない。shell の `read` が、その要求を pipe から読んだと見ている。
- 修正後は、どの回も nvim が印のファイルを書いた。`echo` の行は、GUI の標準エラーに出た。

`SHELL` を `/bin/bash` (3.2.57)、`/bin/sh` (posix モードの bash 3.2.57)、`/bin/dash`、`/bin/ksh` (93u+ 2012-08-01) にしても試した。`.bash_profile` と `.profile` にも、同じ行を書いた。修正前は各行 3 回、修正後は各行 5 回である。どの shell でも、結果は zsh の表と同じだった。fish はこのマシンにないので、試していない。

GUI は、nvim の stdin と stdout にする pipe を、shell に fd 3 と fd 4 で渡す。script は `exec nvim --embed … <&3 >&4 3<&- 4>&-` で、2 つを nvim の stdin と stdout に移す。shell 自身の stdin は `/dev/null` で、stdout は GUI の標準エラーである。

- fd の番号は 3 と 4 にした。POSIX がリダイレクトで使えると保証する番号は、0 から 9 だけである。
- 修正後に、`lsof` で fd を確かめた (1 回)。`.zprofile` を読む zsh では、fd 0 が `/dev/null`、fd 1 が GUI の標準エラー、fd 3 と fd 4 が 2 つの pipe だった。zsh は、ほかの pipe を持っていなかった。
- nvim は、2 つの pipe を fd 9 と fd 10 に持ち、fd 0 と fd 1 は標準エラーと同じファイルだった。`--embed` の nvim は RPC の fd を移す、という [D28](#d28-gui-は-nvim-のプロセスが終わったら終わる) の見立てと合う。
- `.zprofile` が起こした背景のジョブも、fd 3 と fd 4 に同じ pipe を持っていた。そのため、D28 の reader はこれからも要る。ジョブの stdout は GUI の標準エラーなので、ジョブが後で stdout に書いても、nvim との pipe には届かない。
- login shell の設定が fd 3 か fd 4 を閉じると、nvim は起動しない。`.zprofile` に `exec 3<&-` を書くと、zsh は `3: bad file descriptor` を書いて終了状態 1 で終わった。GUI は、起動できない理由を示して終わった (1 回)。
- 起動できないときに示すコマンドには、`3<&0 4>&1` を付けた。付けないと、ターミナルに貼ったコマンドは、zsh でも bash でも `3: bad file descriptor` で終わった (各 1 回)。付けると、`command not found: nvim` と nvim の `Unknown option argument` が、zsh でも bash でも読めた (各 1 回)。

Rust の std には、子プロセスの fd 3 と fd 4 を決める安定した API がない。GUI は `pre_exec` の中で、`fcntl` の `F_DUPFD_CLOEXEC` で 2 つの pipe を fd 5 以上に写してから、`dup2` で fd 3 と fd 4 に置く。

- `dup2` だけで置く版では、zsh が `3: bad file descriptor` で終わった (1 回)。nvim の stdin にする pipe の読む側が、もともと fd 3 にあったと見ている。`dup2` は、同じ番号への複製では close-on-exec を外さないので、その fd は exec で閉じる。
- `pre_exec` があると、std は `posix_spawn` ではなく `fork` で shell を起動する。release ビルドのテストから、nvim 0.12.6 を起動する `nvim::spawn` を 22 回ずつ呼び、最初の 2 回を捨てて、戻るまでの時間を測った。修正前と修正後を 4 組ずつ測った。load average は 0.8 から 1.4 だった。
- 組ごとの中央値は、修正前が 0.16–0.35 ms、修正後が 0.80–1.31 ms だった。すべての回の範囲は、修正前が 0.15–0.47 ms、修正後が 0.67–2.56 ms だった。
- 何もしない `pre_exec` でも、組ごとの中央値は 0.86–1.44 ms だった (2 組)。差は `pass_pipes` ではなく、`fork` の経路から来ている。
- GUI の起動では測っていない。[D16](#d16-起動の速さ-r71-r72) の最初のフレームまでの約 100 ms に比べて小さいと見ている。

GUI が起動を `GetApiInfo` の返事で判断する規則 ([D29](#d29-csh-と-tcsh-には対応しない)) は変えない。`--help` の nvim は、説明を stdout に書いてから、返事をせずに終わるからである。

次の案は採らなかった。

- script が `exec` の前に印を書き、GUI が印までのバイト列を読み捨てる。stdout に書く設定は直るが、stdin を読む設定は直らない。設定が起こした背景のジョブが、印の後に stdout に書くバイト列も残る。
- `rpc::Decoder` が、正しいメッセージの形になるまでバイト列を読み飛ばす。msgpack には区切りがないので、nvim のメッセージがどこから始まるかを、バイト列からは決められない。
- shell の stdout を `/dev/null` にする。pipe から外れるのは同じだが、ターミナルから起動した GUI でも、設定が stdout に書いたものを読めなくなる。
- `/bin/sh -c 'exec 3<&0 4>&1 </dev/null >&2 "$SHELL" -lc …'` のように、別の shell で fd を移してから login shell を起動する。`pre_exec` はいらないが、起動のたびに shell をもう 1 つ起動する。`HOME`、`USER`、`SHELL`、`TERM`、`PATH` だけの環境で、`/bin/sh -c 'exec /usr/bin/true'` と `/usr/bin/true` を、先に 2 回捨ててから 15 回ずつ、2 組測った。組ごとの中央値は 3.96–4.01 ms と 1.68–1.81 ms で、約 2.2 ms 遅かった。すべての回の範囲は 3.70–4.19 ms と 1.47–1.93 ms だった。

## D35 ブロック要素はフォントの字形でなく矩形で描く

GitHub issue #53 で、`:terminal` の中の Claude Code のロゴが少し崩れていると報告があった。ロゴは `▐▛███▜▌`、`▝▜█████▛▘`、`▘▘ ▝▝` の 3 行で、どの文字も U+2580 から U+259F のブロック要素である。issue の画像では、列の境目に縦の筋が、行の境目に横の筋が見えた。

2026-12-01 に、macOS 27.0.1 で調べた。`guifont` は `PlemolJP Console NF Medium:h12:w7`、`linespace` は 2 である。CoreText で測った大きさは次のとおりである。

| | 幅 | 高さ |
|---|---|---|
| セル | 7 pt (`w7`) | 16.1 pt (ascent 11.4 + descent 2.7 + `linespace` 2) |
| `█` の字形 | 6.336 pt | 15.144 pt (baseline の 4.08 pt 下から 11.064 pt 上まで) |

- GUI の `Font::load`、`Font::rasterize`、`frame::place` を通して、3 × 3 個の `█` を表示倍率 2 で重ね、画素ごとに覆う割合を求めた。結果は実行で変わらないので、各条件 1 回とした。
- 列の境目ごとに、覆う割合が 0% の画素と 67% の画素が 1 つずつできた。行の境目には、2 から 3 ピクセルの隙間ができた。
- issue の画像では、列の周期が 14 ピクセルで、そのうち 12 ピクセルが前景色だった。行は、前景色が 30 ピクセル、隙間が 3 ピクセルだった。どちらも計算と合う。
- 隙間からはセルの背景色が見える。Claude Code はロゴの背景を黒にするので、筋は黒く見えた。

設定を変えても、隙間かはみ出しが残る。

| 設定 | 列の境目 | 行の境目 |
|---|---|---|
| `w7`、`linespace` 2 | 0% の画素と 67% の画素 | 2 から 3 ピクセルの隙間 |
| `linespace` 2 だけ | 一部の列の右端に 67% の画素が 1 つ | 2 から 3 ピクセルの隙間 |
| `w7` だけ | 0% の画素と 67% の画素 | 隙間はない。字形は下のセルへ 3 ピクセルはみ出す |
| どちらもなし | 一部の列の右端に 67% の画素が 1 つ | 隙間はない。字形は下のセルへ 3 ピクセルはみ出す |
| 起動時のフォント (Menlo 12 pt) | 一部の列の右端に 76% の画素が 1 つ | 3 から 4 ピクセルの隙間 |

- Menlo の `█` の高さは 12.23 pt で、行の高さ 13.97 pt より低い。設定がなくても、行の間に隙間ができる。
- このマシンでは、CoreText は `SF Mono` という名前のフォントを見つけなかった。そのため、起動時のフォントは Menlo になる。
- 字形の大きさはフォントの設計で決まる。セルの大きさは、`wN`、`0` の送り幅、ascent、descent、leading、`linespace` で決まる。両者が一致する保証はない。

WezTerm は、`custom_block_glyphs` が既定で true である。このとき WezTerm は、ブロック要素と罫線を、フォントを使わずに自分で描く。

そこで GUI も、ブロック要素を、セルを 8 等分した位置で区切った矩形で描く ([spec.md のブロック要素](spec.md#ブロック要素-r410))。

- 辺の位置はピクセルに丸める。セルの境目もピクセルに揃っているので、隣のセルとの間に隙間も重なりもできない。
- 字形を使わないので、フォントと `linespace` によらず、セルの高さ全体を埋める。
- `░`、`▒`、`▓` は、前景色を不透明度 25%、50%、75% で重ねる。点の模様にはしない。模様の細かさを決める根拠がないからである。
- bold と italic は形を変えない。矩形はすでにセルを埋めているので、太らせる余地がない。傾けると、隣のセルとの間に隙間ができる。
- `ambiwidth=double` のときに 2 セルで送られる文字を、`strdisplaywidth()` で数えた。nvim 0.12.6 を `--clean -n -i NONE` で起動した (1 回)。U+2580 から U+258F と U+2592 から U+2595 の 20 文字が 2 セルだった。2 セルの文字は、2 セル分の横幅を 8 等分する。

修正の前と後で、実際のウィンドウの画素を spec.md の矩形と比べた。条件は次のとおりである。

- GUI は `run_inactive` で起動し、自分のウィンドウを `CGWindowListCreateImage` で撮った。表示倍率は 2 である。
- nvim 0.12.6 を `--clean -n -i NONE` で起動し、`guifont` と `linespace` は上と同じにした。
- ロゴの 3 行、3 × 3 個の `█`、`▀▄▌▐░▒▓` を、前景色 `#d77757`、背景色 `#000000` で表示した。既定の背景色は `#ffffff` である。
- 各行のセルの画素を、spec.md の矩形から求めた色と比べ、どれかの成分が 8 ビットの値で 1 より大きく違う画素を数えた。前と後で 1 回ずつ撮った。

| | spec と違う画素 | 3 × 3 個の `█` の下のセルにはみ出した画素 |
|---|---|---|
| 修正前 | 4326 | 78 |
| 修正後 | 0 | 0 |

罫線 (U+2500 から U+257F) にも同じ問題がある。`w7` と `linespace` 2 では、`│` も行の境目ごとに 2 から 3 ピクセル途切れた。nvim 0.12.6 の縦分割線の既定の文字は `│` である (`--clean -n -i NONE` で 1 回確かめた)。罫線を矩形で描くには、線の太さ、二重線の間隔、破線の数を GUI が決める必要がある。弧と斜線は矩形では描けない。そのため、罫線はこの判断とは別に扱う ([D38](#d38-罫線はフォントの字形でなく矩形と弧で描く))。

## D36 経路の変化で破棄した preedit は次の flush まで描く

GitHub issue #60 の 2 つ目の点である。[D27](#d27-手元の最後の-flush-だけを描く) は、main が 1 つのブロックで描くのは 1 回までだと書いていた。経路の変化で preedit を破棄すると、2 回描くことがあった。

`mode_change` か cmdline の種類の変化で経路が IME から生に変わると、`Input` は preedit を破棄する (R3.8)。修正前の `Input` は、このとき `ClearPreedit` を返した。GUI は、最後に作ったフレームを preedit なしで、すぐに `present` した。同じブロックに描く `flush` があれば、main はそのフレームも `present` した。`present` のたびに transaction を commit するので ([D19](#d19-present-のたびに-core-animation-の-transaction-を-commit-する))、画面には後のフレームが残る。表示の誤りは見つかっていない。

経路を変えるメッセージは 2 種類ある。

- `mode_change` は redraw のイベントである。同じ通知の最後に `flush` が来る ([D13](#d13-flush-は-redraw-の通知の最後に来る))。
- cmdline の種類は、フックの `neovim_gui_cmdtype` の通知で届く。この通知は redraw とは別に、`flush` より先に届く ([D7](#cmdline-を出てから-mode_change-が届くまで))。

経路を変えるメッセージから次の `flush` までの時間を、2026-12-01 に `tools/measure.py discard-flush` で測った。マシンは同じ Apple M2 Pro で、macOS 27.0.1、nvim 0.12.6 である。

- nvim は `--embed --clean -n -i NONE` で起動し、GUI と同じ要求で 80x24 で attach して、フックを入れた。
- 経路を IME にするキーを打ち、nvim が 0.2 秒何も書かなくなってから、表の右のキーを送った。
- 時間は、経路を変えるメッセージを読んだ時刻から、次の `flush` を読んだ時刻までである。1 回の読み取りで両方が届けば 0 になる。
- 各 10 回で、load average は 0.9 から 1.4 だった。

| 経路を IME にした状態と、送るキー | 経路を変えるメッセージ | 次の `flush` まで | `flush` が同じ通知にあった回数 | 同じ読み取りで届いた回数 |
|---|---|---|---|---|
| insert で `<C-c>` | `mode_change` | 0.00 ms (0.00–0.00 ms) | 10 | 10 |
| insert で `<C-r>=` | 種類の通知 | 0.80 ms (0.39–1.01 ms) | 0 | 0 |
| `/` で `<C-c>` | 種類の通知 | 0.50 ms (0.23–0.95 ms) | 0 | 0 |
| `?` で `<C-c>` | 種類の通知 | 0.51 ms (0.23–0.97 ms) | 0 | 0 |
| `input()` で `<C-c>` | 種類の通知 | 0.39 ms (0.23–0.78 ms) | 0 | 0 |
| `/` で `<C-j>` | 種類の通知 | 0.05 ms (0.00–0.10 ms) | 0 | 2 |
| `input()` の後に `:sleep 500m` があり、`<C-j>` で受け付ける | 種類の通知 | 0.10 ms (0.03–0.13 ms) | 0 | 0 |
| `input()` の後に `lua vim.uv.sleep(500)` があり、`<C-j>` で受け付ける | 種類の通知 | 501.51 ms (501.12–502.09 ms) | 0 | 0 |
| `input()` の後に `lua vim.uv.sleep(500)` があり、`<C-c>` で出る | 種類の通知 | 0.69 ms (0.20–0.90 ms) | 0 | 0 |

- 時間は中央値と範囲である。
- 90 回のすべてで、経路を変えるメッセージの後に `flush` が来た。cmdline に入るとき (`<C-r>=`) も、出るときも同じだった。
- `<C-c>` は、コマンドの行の残りを中断する。`input()` の後の処理は動かず、`flush` はすぐ来た。
- `:sleep` は、眠る前に画面を `flush` する。`vim.uv.sleep` は `flush` しないので、nvim は眠り終えてから `flush` した。
- 表の送るキーは、nvim に届いたときの nvim の動きを見るためのものである。preedit がある間、Ctrl のキーは IME に渡り、IME が使えば nvim には届かない。たとえば、macSKK は `<C-j>` を確定に使う。

経路の変化で preedit を破棄したときは、描き直さない。最後のフレームの preedit が、nvim の次の `flush` のフレームまで残る。

- `Input` は、`DiscardMarkedText` の後に `ClearPreedit` ではなく `ClearPreeditAtFlush` を返す。確定で使うのと同じ効果である ([D24](#d24-確定した-preedit-は次の-flush-まで描く))。
- D24 は、nvim の次の `flush` が来るとは限らない変化だけを、すぐに描き直すと決めた。経路が変わるのは nvim のモードか cmdline の種類が変わったときで、その後には `flush` が来る。そのため、確定と同じく描き直さない側に入る。
- `set_mode` と `set_cmdtype` は、描き直す効果を返さなくなった。main がブロックの中で描くのは、手元の最後の `flush` のときだけになる。
- `discardMarkedText()` の中から IME が `unmarkText`、空の `setMarkedText`、`insertText` を呼んでも、`Input` の preedit はもうないので、描き直す効果は返らない。これはコードを読んで確かめた。
- `mode_change` から来た破棄では、`flush` が同じ通知にあるので、見た目は変わらない。
- 表の `vim.uv.sleep` と `<C-j>` の行のように、cmdline を受け付けた後で nvim が `flush` せずに動き続けると、破棄した preedit はその間ずっと画面に残る。cmdline も同じ間だけ残り、次の `flush` のフレームで両方が消える。修正前は、preedit だけがすぐに消えた。
- 最後の `flush` が [描く flush](spec.md#描く-flush-r47) の規則で描けないときは、preedit は次に描く `flush` まで残る。確定のときと同じである。

AppKit テストの手順 12 は、破棄の後に、ウィンドウから preedit が消えることを確かめる。修正の前に 3 回、修正の後に 3 回流し、すべて通った。手順 12 の破棄は `mode_change` から来るので、修正の前後で画面の違いは出ない。golden の R3.8 の 4 つのケースは、修正前の `Input` では `ClearPreedit` が返るので失敗し、修正後は通った。

ほかに 2 つの方法を考えた。

- 修正前のまま、D27 に例外として書く。2 回の `present` で表示の誤りは見つかっていないが、「1 回まで」の規則に例外が残る。
- 最後の `flush` ではフレームのインスタンスだけを作り、ブロックの残りを扱った後で 1 回だけ `present` する。preedit はすぐに消える。しかし、`on_output` と描画を、作る処理と `present` する処理に分けることになる。その約束は app の制御の流れにあり、golden では確かめられない。

## D37 右端に収まらない preedit は左にずらす

GitHub issue #65 で、右端の列で幅 2 の文字の変換を始めると、通常のカーソルが残ると報告があった。

それまでの規則では、preedit をカーソルのセルから右へ並べ、grid の右端を超える文字は描かなかった。

- 右端の列から幅 2 の文字で始まる preedit は、1 文字も描かれなかった。preedit のカーソルも描かれず、フレームの通常のカーソルだけが見えた。
- 使う人の macSKK は `showsMarkedTextMarker = NO` なので ([D20](#d20-inserttext-の制御文字は取り除かない))、preedit は幅 2 のかなから始まる。
- `wrap` のある buffer に全角の文章を書くと、画面の行の終わりで、カーソルが右端の列に来ることがある (推測)。
- 本当の問題は、残ったカーソルではなく、変換中の文字が確定まで見えないことである。

3 つの案を比べた。

- 次の行に折り返す。確定した後と同じ位置に見える。ただし、行をまたいで並べる処理が要る。grid の最後の行では折り返せない。preedit が 2 行にまたがると、候補ウィンドウが 2 行目に重なる。右端に入らない幅 2 の文字の分、セルが 1 つ空く。
- カーソルのある window の中で折り返す。GUI は `ext_multigrid` を使わないので、window の範囲を nvim から受け取る必要がある。nvim 0.12.6 を `--clean -n -i NONE` で起動し、`ModeChanged`、`WinEnter`、`WinResized`、`VimResized`、`OptionSet` の autocmd で `getwininfo()` の範囲を `rpcnotify` で送る試作を動かした (1 回)。範囲は `mode_change` より先に届いた。ただし、core の公開 API と golden が変わる。number の列の幅が変わったときは、どの autocmd も起きない (推測)。
- 左にずらす。1 行のままなので、上の扱いはどれも要らない。代わりに、カーソルの左にある、直前に書いた文字を隠す。確定すると、文字は nvim が置く位置に移る。

2026-12-01 に、ほかの端末の main のソースを読んだ。

- WezTerm は、カーソルの列から、行の複製に preedit を上書きするだけである (`wezterm-gui/src/termwindow/render/screen_line.rs` と `Line::overlay_text_with_attribute`)。ずらしも折り返しもしない。
- Alacritty は、preedit の終わりが右端を超えないように、始まりの列を左にずらす (`alacritty/src/display/mod.rs` の `draw_ime_preview`)。端末の幅より長い preedit は、`…` を付けて縮める。

GUI は左にずらす ([spec.md の preedit](spec.md#preedit-r43-r48-r49))。

- preedit の右隣の 1 セルも収まるようにずらす。preedit のカーソルは選んだ範囲の終わりに置くので ([D23](#d23-preedit-のカーソルは選んだ範囲の終わりに置く))、ふつうは preedit の右隣に来る。
- ずらしたときは、カーソルが preedit の末尾にないと、元のカーソルのセルが右隣に来る。最初は、そのセルを既定の背景色で塗り、フレームの通常のカーソルを隠した。GitHub issue #106 で、塗る代わりに、preedit がある間はフレームのカーソルを描かないことにした ([spec.md の preedit](spec.md#preedit-r43-r48-r49))。
- grid の幅より長い preedit は縮めない。左端から並べ、右端を超える文字は描かない。SKK は 1 語ずつ変換するので、そこまで長い preedit は起きにくい (推測)。
- このとき、右端で切った文字が幅 2 なら、最後の列が空く。
- GUI は window の境目を知らない。そのため、縦に分割した左の window では、preedit は今までどおり仕切りを越えて右の window に重なる。

## D38 罫線はフォントの字形でなく矩形と弧で描く

GitHub issue #72 で、`linespace` が 0 より大きいと、罫線の縦線 `│` が行の境目ごとに途切れると報告があった。nvim の縦分割線の既定の文字は `│` なので、`:vsplit` の分割線が点線のように見える。原因は D35 のブロック要素と同じである。GUI は罫線をフォントの字形で描くが、字形の大きさはセルの大きさと合わない。

issue では、2026-12-01 に、macOS 27.0.1、表示倍率 2 で、D35 と同じ方法で 3 × 3 個の `│` を重ねた。結果は実行で変わらないので、各条件 1 回である。

| `guifont` | `linespace` | 行の境目 |
|---|---|---|
| `PlemolJP Console NF Medium:h12:w7` | 2 | 2 から 3 ピクセルの隙間 |
| `PlemolJP Console NF Medium:h12` | 0 | 隙間はない。字形は下のセルへ 3 ピクセルはみ出す |
| 起動時のフォント (Menlo 12 pt) | 0 | 隙間はない。字形は上と下のセルへ 2 ピクセルずつはみ出す |

- PlemolJP の `│` の高さは 15.144 pt で、`linespace` 2 の行の高さ 16.1 pt より低い。
- Menlo の `│` の高さは 15.29 pt で、行の高さ 13.97 pt より高い。設定がなくても、字形は隣の行に重なる。

同じ日に、12 pt の字形を CoreText で測った。`CTFontGetBoundingRectsForGlyphs` で字形の矩形を取った。`║` は 1200 pt で描き、字形の中央の行で、線と隙間の幅を数えた。各フォント 1 回である。

| フォント | `│` の幅 | `┃` の幅 | `║` の線、隙間、線 | 下線の太さ |
|---|---|---|---|---|
| PlemolJP Console NF Medium | 0.744 pt | 1.488 pt | 0.75、0.74、0.74 pt | 0.924 pt |
| Menlo | 0.9375 pt | 1.875 pt | 0.94、0.94、0.94 pt | 0.527 pt |

- どちらのフォントも、太線は細線の 2 倍の幅である。二重線は、細線と同じ幅の 2 本の線を、細線と同じ幅だけ空けて並べる。
- `║` の 2 本の間の隙間は、`│` の線とちょうど同じ位置にある。
- 横線の `─` は、PlemolJP で 0.792 pt、Menlo で 1.008 pt で、`│` より少し太い。

そこで GUI は、罫線を、セルの中央を通る矩形で描く ([spec.md の罫線](spec.md#罫線-r411))。

- 細線の太さは、フォントの `│` の幅をピクセルに丸めて決める。太線は細線の 2 倍にする。二重線は、細線 2 本を、細線 1 本分の隙間を空けて並べる。測った 2 つのフォントと同じ比である。
- 縦線と横線で太さを分けない。弧は縦線と横線をつなぐので、太さが違うと円で描けないからである。
- 下線の太さは使わない。表示倍率 2 で丸めると、PlemolJP では 2 ピクセル、Menlo では 1 ピクセルになる。`│` の幅は、それぞれ 1.49 ピクセルと 1.875 ピクセルである。下線の太さを使うと、Menlo の線は字形の半分ほどの太さになる。`│` の幅を丸めると、1 ピクセルと 2 ピクセルになる。
- 線の帯は、セルの左端か上端と、セルの大きさだけで決まる。同じ列のセルの縦線と、同じ行のセルの横線は、同じ帯でつながる。
- bold と italic は形を変えない。D35 のブロック要素と同じである。
- `ambiwidth=double` のときに 2 セルで送られる罫線を、`strdisplaywidth()` で数えた。nvim 0.12.6 を `--clean -n -i NONE` で起動した (1 回)。U+254C から U+254F と U+2574 から U+257F の 16 文字が 1 セルで、ほかの 109 文字は 2 セルだった。2 セルの文字は、2 セル分の横幅の中央に線を通す。

弧 `╭╮╯╰` は矩形では描けない。弧を字形のまま描くと、隣の `│` と `─` の矩形と、線の太さも位置も合わない。そこで、曲がった部分だけを CoreGraphics で描いて atlas に入れ、まっすぐな部分は矩形で描く。

- 曲がった部分は、1 辺が `floor(min(セルの幅, セルの高さ) / 2)` ピクセルの正方形に入れる。PlemolJP の `╭` も、`│` の中央からセルの右端まで、セルの幅の半分ほどで曲がる。
- セルの幅は列によって 1 ピクセル違う。正方形の大きさは丸める前のセルの大きさで決まるので、1 つの弧の文字につき、形は 1 つで済む。
- 正方形の辺で、弧の線は細線の帯とちょうど重なる。まっすぐな部分は矩形なので、隣のセルの線とピクセル単位でつながる。
- その後、セルの幅と高さを整数ピクセルにした ([D41](#d41-セルの幅と高さを整数ピクセルにする))。正方形の大きさは、丸めた後のセルの大きさで決まる。

斜線 `╱╲╳` は、フォントの字形のまま描く。斜線は矩形で描けず、斜線が途切れて困る場面は報告も測定もないからである。困る場面が出たら、弧と同じく CoreGraphics で描ける。その後、斜線も GUI が描く線にした ([D44](#d44-斜線もフォントの字形でなく線で描く))。

修正の前と後で、実際のウィンドウの画素を数えた。条件は次のとおりである。

- GUI は `run_inactive` で起動し、自分のウィンドウを `CGWindowListCreateImage` で撮った。表示倍率は 2 である。
- nvim 0.12.6 を `--clean -n -i NONE` で起動した。
- 下の 7 行を、前景色 `#d77757`、背景色 `#000000` で表示した。既定の背景色は `#ffffff` である。
- セルの境目は、セルの背景を市松模様に塗った画面で、色が変わる位置から求めた。`firstRectForCharacterRange` が返すセルの矩形と一致することも確かめた。
- 上下に隣り合い、共有する辺に縦線が届くセルは 27 組ある。各組で、辺から 4 分の 1 セル以内の画素の行を調べた。列の中に、背景色から前景色へ 50% 以上進んだ画素が 1 つもない行を、途切れた行として数えた。破線は数えていない。
- 各条件で、前と後に 1 回ずつ撮った。報告者の設定では、前に 3 回、後に 2 回撮り、出力はどれも同じだった。

```
│┃║┆╎
│┃║┆╎
│┃║┆╎
╭─┬─╮┏━┓╔═╗
│ │ │┃ ┃║ ║
├─┼─┤┣━┫╠═╣
╰─┴─╯┗━┛╚═╝
```

| `guifont` | `linespace` | 途切れた行 (前) | 途切れた行 (後) |
|---|---|---|---|
| `PlemolJP Console NF Medium:h12:w7` | 2 | 57 | 0 |
| `PlemolJP Console NF Medium:h12` | 0 | 0 | 0 |
| 起動時のフォント (Menlo 12 pt) | 0 | 0 | 0 |
| 起動時のフォント (Menlo 12 pt) | 2 | 54 | 0 |

- 横に隣り合う 24 組のセルの横線は、どの条件でも、前も後も辺で途切れなかった。
- Menlo で `linespace` 0 のとき、修正前は、字形が上の空の行へ 14 画素はみ出した。修正後は 0 画素だった。

線の太さも比べた。セルの中央を横切る画素のうち、50% 以上進んだ画素の数である。`+` は、二重線の 2 本を分けて数えた値である。

| フォント | | `│` | `┃` | `║` | `─` | `━` | `═` |
|---|---|---|---|---|---|---|---|
| PlemolJP (`w7`、`linespace` 2) | 前 | 1 | 3 | 2+2 | 2 | 4 | 1+1 |
| PlemolJP (`w7`、`linespace` 2) | 後 | 1 | 2 | 1+1 | 1 | 2 | 1+1 |
| Menlo (`linespace` 2) | 前 | 2 | 4 | 2+2 | 2 | 4 | 2+2 |
| Menlo (`linespace` 2) | 後 | 2 | 4 | 2+2 | 2 | 4 | 2+2 |

- Menlo の線の太さは変わらなかった。
- PlemolJP の線は、`│` と `═` のほかは細くなった。`│` の幅 1.49 ピクセルを丸めると、細線は 1 ピクセルになり、太線は 2 ピクセルになるからである。字形の線は幅が 1.5 ピクセル前後なので、アンチエイリアスで 2 ピクセルにまたがっていた。

## D39 fish でも引数を変えずに渡す

GitHub issue #60 の 3 つ目の点である。GUI は、nvim の起動引数を POSIX shell の規則で単一引用符に囲み、login shell に渡していた。fish は、単一引用符の中でも `\\` と `\'` をエスケープとして読む。fish 4.9.3 の fish-language(1) にも、そう書いてある。その後、`SHELL` が fish のときに、第三者が名前を付けたファイルを開くと、意図しないコマンドが動くおそれがあると報告があった。

2026-12-01 に確かめた。マシンは同じ Apple M2 Pro で、macOS 27.0.1 である。fish は、4.9.3 の公式の `.app` に入っている実行ファイルを、インストールせずに使った。nvim は 0.12.6 である。

修正前の引用で、`quote_survives_the_login_shell` と同じ 11 個の引数を、`fish -lc "printf '%s\n' …"` に渡した。`HOME` と作業ディレクトリは、空の一時ディレクトリにした。各 1 回である。

| 引数 | fish で届いたもの |
|---|---|
| `plain`、`two words`、`it's`、空文字列、`$HOME` などを含む引数、UTF-8 でない 2 つ | 変わらずに届いた |
| `a\\b` | `a\b` |
| `ends\` | `Unexpected end of string, quotes are not balanced`、終了状態 127 |
| `x\'y` | 同じ構文エラー |
| `\'` の並びで引用符を閉じ、その後ろにコマンド置換を置いた引数 | コマンド置換が動き、作業ディレクトリに印のファイルができた |

- fish は、引用の中の `\'` を引用符 1 つとして読む。そのため、引数の中の `\'` の並びが、GUI の引用符を早く閉じる。その後ろの引数の文字は、fish のコードとして読まれる。
- GUI の起動と同じ `nvim::spawn` でも確かめた。同じコマンド置換を引数に入れると、`SHELL` が fish なら印のファイルができ、`/bin/zsh` ならできなかった。コマンド置換は、`exec nvim` より前に動く。
- GUI は、自分の起動引数をそのまま nvim に渡す (R1.3)。ファイル名を GUI の引数にして起動すると、そのファイル名がそのまま fish に読まれる。
- `/bin/sh`、`/bin/bash`、`/bin/zsh`、`/bin/dash`、`/bin/ksh` では、11 個の引数がすべて変わらずに届いた。POSIX shell の単一引用符の中では、どの文字も特別な意味を持たないからである。

fish でも、起動そのものは動いた。`SHELL` を fish にして、nvim を起動する `nvim::` と `session::` の単体テスト 12 個を流すと、すべて通った。`config.fish` に印を書かせ、login shell の fish が 11 回起動したことも確かめた。`-lc`、`exec`、`<&3 >&4 3<&- 4>&-` は、fish でも POSIX shell と同じように働く。

GUI は、引数の中の `\` も、`'` と同じように単一引用符の外に書く。`'` は `'\''` に、`\` は `'\\'` になる。

- 単一引用符の中には、`'` も `\` も残らない。fish の単一引用符の中で意味を持つのは `\\` と `\'` だけなので、中の文字はすべてそのまま読まれる。
- 引用符の外の `\'` と `\\` は、POSIX shell でも fish でも、`'` と `\` の 1 文字になる。
- 修正後の引用で、同じ 11 個の引数を 6 つの shell に渡した。どの shell でも、すべての引数が変わらずに届き、印のファイルはできなかった。各 1 回である。
- 修正後は、`nvim::spawn` に同じコマンド置換を渡しても、`SHELL` が fish で印のファイルはできなかった (1 回)。
- 起動できないときに alert で示すコマンドも、同じ引用で書く。ターミナルの shell が fish でも、貼ったコマンドの引数は変わらない。

ほかに 2 つの方法を考えた。

- fish を、csh と tcsh のように対応しない shell に足す ([D29](#d29-csh-と-tcsh-には対応しない))。fish を login shell にしている人は、GUI を起動できなくなる。引用の 1 文字を直せば、起動の行はそのまま fish で動く。
- 引数を shell のスクリプトに入れず、環境変数などで別に渡す。login shell の引用の規則に頼らなくなる。しかし、nvim を起動する経路 ([D10](#d10-nvim-は-login-shell-経由で起動する)、[D28](#d28-gui-は-nvim-のプロセスが終わったら終わる)、[D34](#d34-nvim-との-pipe-は-shell-の-fd-3-と-fd-4-で渡す)) を作り直すことになる。

POSIX shell と fish のほかの shell は確かめていない。単一引用符の規則が違う shell、たとえば nushell、PowerShell、xonsh、elvish で、引数がそのまま届くかは分からない。

その後、GUI は起動引数を nvim に渡さなくなった ([D40](#d40-gui-の起動引数を-nvim-に渡さない))。この引用は、テストが `run_inactive` に渡す引数と、起動できないときに示すコマンドに使う。

## D40 GUI の起動引数を nvim に渡さない

[D39](#d39-fish-でも引数を変えずに渡す) で、引用を POSIX shell と fish の両方に合わせた。それでも、ほかの shell で引数がそのまま届くかは分からない。GUI は、起動引数のバイト列を shell のスクリプトに埋め込んでいた。そのスクリプトを読む shell は `SHELL` で決まり、種類に限りがない。shell ごとに引用の規則を調べても、知らない shell については、引数がコードとして読まれないとは言えない。

起動引数を使う場面を調べた。

- Dock、Finder、`open` から起動した GUI は、起動引数を受け取らない。GUI はファイルを開く Apple Event も扱わない。
- GUI を使う人は、ターミナルからファイルを引数にして起動していない。ファイルは nvim の中で開く。[philosophy.md](philosophy.md#原則) は、nvim でできることを GUI に入れないと決めている。
- 起動引数を使っていたのは、テストだけである。AppKit テストと login shell のテストは、`--clean -n -i NONE`、`-c`、`--cmd` を GUI の起動引数として nvim に渡していた。

GUI は、起動引数を nvim に渡さない (R1.3)。

- 本番の入口 `run` は、起動引数を受け付けない。引数があれば、[起動できないとき](spec.md#起動できないとき-r19) の扱いで、理由を示して終わる。
- そのため、login shell に渡すスクリプトは `exec nvim --embed <&3 >&4 3<&- 4>&-` だけになる。外から来たバイト列は入らないので、どの shell でも、引数がコードとして読まれることはない。
- テストの入口 `run_inactive` は、保存名を空にし、受け取った引数を nvim に渡す。引数はテストが書いた固定の文字列で、引用は D39 の規則のままである。

ほかの引数を黙って捨てずに、起動を断る。ファイルを引数にして起動した人は、空の nvim を見る前に、GUI がファイルを開かないことを知る。

ウィンドウの保存名を変える `--instance NAME` もやめた。GUI を複数並べるときに、ウィンドウごとに位置を覚えさせるための引数だった。GUI を使う人は、GUI を 1 つで使う。タブと分割は nvim が持つ。

- 保存名は、これまでの既定の `main` に固定する。保存されている位置は、そのまま使える。
- `open -n` で 2 つ目の GUI を起動すると、2 つは同じ保存名を使う。後から動かしたほうの位置が残り、次はどちらも同じ位置で開くと考える。確かめていない。

断ると、macOS が起動のときに引数を足す場合に、普段の起動まで壊れる。2026-12-01 に、macOS 27.0.1 で確かめた。受け取った引数を書き出すだけのスクリプトを `.app` にして、`open` で 3 回起動した。3 回とも、引数は 0 個だった。`open --args file.txt` で起動すると、`file.txt` の 1 個だけが届いた。Dock から起動したときも同じ LaunchServices を通るので、引数は届かないと考える。Dock からは確かめていない。

ほかに 2 つの方法を考えた。

- 起動引数を残し、shell のスクリプトには入れずに、環境変数で `/bin/sh` に渡す。`/bin/sh` は POSIX shell なので、引用の規則が分かっている。2026-12-01 に、`/bin/sh`、`/bin/bash`、`/bin/zsh`、`/bin/dash`、`/bin/ksh`、fish 4.9.3 を login shell にして試した。14 個の引数が、どの shell でも変わらずに届いた (各 1 回)。ただ、起動のたびに `/bin/sh` を 1 回余分に exec する。[D34](#d34-nvim-との-pipe-は-shell-の-fd-3-と-fd-4-で渡す) では、同じ形が約 2.2 ms 遅かった。使われていない機能のために、この時間を足すことはしない。
- D39 の引用のままにする。POSIX shell と fish のほかの shell では、安全と言えないまま残る。

その後、GUI はファイルを開く Apple Event を扱うようになった ([D42](#d42-finder-と-dock-から開くファイルは-user-autocmd-で-nvim-に渡す))。起動引数は、今も受け付けない。

## D41 セルの幅と高さを整数ピクセルにする

GitHub issue #78 で、セルの幅と高さが列や行によって 1 ピクセル違うことを取り上げた。GUI は、セルの幅と高さを丸める前の小数のまま使い、セルの境目だけをピクセルに丸めていた。

issue では、#72 の確認で撮った GUI のウィンドウから、セルの境目を読んだ。2026-12-01 に、macOS 27.0.1、表示倍率 2 で、1 回撮った。フォントは起動時のフォント (Menlo 12 pt) で、`linespace` は 2 である。

- 列の境目は 12、26、41、55、70、84、99、113、128 ピクセルだった。列の幅は 14 ピクセルと 15 ピクセルが交互に来る。Menlo の送り幅は 7.2246 pt で、表示倍率 2 では 14.449 ピクセルである。
- 行の高さは、32 ピクセルと 31 ピクセルがあった。

この揺れのために、3 か所で埋め合わせをしていた。

- 波線は、1 セル分の形を、各セルの幅に引き伸ばして描いた。
- 罫線の弧は、正方形の大きさを、丸める前のセルの大きさから決めた ([D38](#d38-罫線はフォントの字形でなく矩形と弧で描く))。
- 斜線を GUI で描くには、セルの大きさごとに形を作るか、形を引き伸ばす必要があった (issue #79)。

小数の幅を選んだ理由は、記録がない。セルの位置を決めたコミット `137603a` は、セルの境目を丸めれば隙間ができない、とだけ書いている。これは、セルの幅と高さを整数ピクセルにしても成り立つ。

issue では、ほかのターミナルのソースも読んだ。どれも、セルの幅と高さを整数ピクセルにしている。

| ターミナル | 幅 | 高さ |
|---|---|---|
| Ghostty | 四捨五入 | 四捨五入 |
| Alacritty | 切り捨て | 切り捨て |
| kitty | 整数 | 切り上げ |

そこで GUI も、セルの幅と高さを整数ピクセルにする ([spec.md のセルの位置](spec.md#セルの位置))。どのセルも同じ大きさになるので、波線は引き伸ばさずに描ける。弧の正方形は、丸めた後のセルの大きさで決まる。斜線の形も、1 文字に 1 つで済む。

丸め方は、四捨五入にする。2026-12-02 に、macOS 27.0.1 で、CoreText から送り幅を取った。送り幅は `0` の送り幅である。値は実行で変わらないので、各フォント 1 回とした。nvim は使っていない。括弧の中は、丸めた値と送り幅との差の割合である。

| フォント | 送り幅 | 表示倍率 | 四捨五入 | 切り捨て | 切り上げ |
|---|---|---|---|---|---|
| Menlo 12 pt | 7.2246 pt | 1 | 7 (-3.1%) | 7 (-3.1%) | 8 (+10.7%) |
| Menlo 12 pt | 7.2246 pt | 2 | 14 (-3.1%) | 14 (-3.1%) | 15 (+3.8%) |
| Menlo 13 pt | 7.8267 pt | 1 | 8 (+2.2%) | 7 (-10.6%) | 8 (+2.2%) |
| Menlo 13 pt | 7.8267 pt | 2 | 16 (+2.2%) | 15 (-4.2%) | 16 (+2.2%) |
| PlemolJP Console NF Medium 11 pt | 5.808 pt | 1 | 6 (+3.3%) | 5 (-13.9%) | 6 (+3.3%) |
| PlemolJP Console NF Medium 12 pt | 6.336 pt | 2 | 13 (+2.6%) | 12 (-5.3%) | 13 (+2.6%) |
| Monaco 12 pt | 7.2012 pt | 1 | 7 (-2.8%) | 7 (-2.8%) | 8 (+11.1%) |

- Menlo、Monaco、Courier New、PlemolJP Console NF Medium、Osaka-Mono を、11、12、13、14 pt で測った。表は、その一部である。
- 表示倍率 2 で、送り幅との差は、四捨五入で 3.3% 以下、切り捨てで 5.3% 以下、切り上げで 6.0% 以下だった。表示倍率 1 では、それぞれ 9.1%、13.9%、11.1% 以下だった。
- 四捨五入のずれは、0.5 ピクセルを超えない。切り捨てと切り上げのずれは、1 ピクセル近くになることがある。
- 四捨五入では、文字の間隔は、詰まることも広がることもある。起動時のフォントの Menlo 12 pt は、表示倍率 2 で 14.449 ピクセルから 14 ピクセルになり、文字の間隔が 3.1% 詰まる。
- セルの高さも、同じ理由で四捨五入にする。

ほかの値は、次のように扱う。

- `wN` と `linespace` は、セルの大きさに足してから丸める。`linespace` は整数のポイントなので、表示倍率を掛けても整数のピクセルである。
- `hN` は丸めない。`hN` はフォントの大きさで、文字の形の大きさを決める。丸めるのはセルの大きさだけなので、文字の形の大きさは変わらない。
- セルの幅と高さは、1 ピクセルより小さくしない。0 ピクセルのセルでは、grid の大きさを計算できないからである。
- レイアウト (R6.1) は、丸めたピクセル数で計算する。描くときのセルの位置と同じ値を使うので、計算した grid は、余白の内側にちょうど収まる。

ピクセルで丸めるので、ポイントで見たセルの大きさは、表示倍率で変わる。PlemolJP Console NF Medium 12 pt の幅は、表示倍率 1 で 6 pt、表示倍率 2 で 6.5 pt になる。同じ大きさのウィンドウでも、表示倍率が変わると、列数と行数が変わる。そこで、表示倍率が変わったら、atlas を作り直すだけでなく、grid の大きさを計算し直す。大きさが変われば `nvim_ui_try_resize` を送る (R5.6)。

ポイントで丸める方法も考えた。

- 表示倍率が変わっても、列数と行数は変わらない。
- ただし、表示倍率 2 では、ずれが 1 ピクセルまで大きくなる。PlemolJP Console NF Medium 12 pt は、12.672 ピクセルの送り幅に対して 12 ピクセルのセルになり、文字の間隔が 5.3% 詰まる。
- ソースを読んだ 3 つのターミナルは、どれもピクセルで丸める。GUI も、表示倍率ごとに、文字の送り幅に近いセルを選ぶ。

修正の前と後で、GUI のウィンドウからセルの大きさを読んだ。条件は次のとおりである。

- 2026-12-02 に、macOS 27.0.1、表示倍率 2 で、GUI を `run_inactive` で起動した。自分のウィンドウを `CGWindowListCreateImage` で撮った。
- nvim 0.12.6 を `--clean -n -i NONE` で起動した。
- 1 行目には `|` U+007C を並べた。表では、この文字を縦棒と呼ぶ。
- 2 行目からは、セルの背景を赤と青の市松模様に塗り、文字の色を背景と同じにした。色が変わる位置を、セルの境目とした。行の高さは、市松模様の行だけで数えた。
- 縦棒は、画素の濃さで重みを付けた中心の位置を求め、隣の縦棒との間隔を測った。
- 各条件で、前と後に 2 回ずつ撮った。2 回の出力は、どの条件でも同じだった。
- 表の値はピクセル数である。括弧の中は、その値になった列、行、間隔の数である。

| `guifont` | `linespace` | | 列の幅 | 行の高さ | 縦棒の間隔 |
|---|---|---|---|---|---|
| 起動時のフォント (Menlo 12 pt) | 0 | 前 | 14 (44)、15 (36) | 27 (1)、28 (19) | 14 (44)、15 (35) |
| 起動時のフォント (Menlo 12 pt) | 0 | 後 | 14 (80) | 28 (20) | 14 (79) |
| 起動時のフォント (Menlo 12 pt) | 2 | 前 | 14 (44)、15 (36) | 31 (1)、32 (16) | 14 (44)、15 (35) |
| 起動時のフォント (Menlo 12 pt) | 2 | 後 | 14 (80) | 32 (17) | 14 (79) |
| `PlemolJP Console NF Medium:h12` | 0 | 前 | 12 (30)、13 (61) | 28 (15)、29 (4) | 12 (30)、13 (60) |
| `PlemolJP Console NF Medium:h12` | 0 | 後 | 13 (86) | 28 (20) | 13 (85) |
| `PlemolJP Console NF Medium:h12` | 2 | 前 | 12 (30)、13 (61) | 32 (13)、33 (3) | 12 (30)、13 (60) |
| `PlemolJP Console NF Medium:h12` | 2 | 後 | 13 (86) | 32 (17) | 13 (85) |
| `PlemolJP Console NF Medium:h12:w7` | 2 | 前 | 14 (82) | 32 (13)、33 (3) | 14 (81) |
| `PlemolJP Console NF Medium:h12:w7` | 2 | 後 | 14 (80) | 32 (17) | 14 (79) |

- 修正の前は、縦棒の間隔も、列の幅と同じく 1 ピクセル揺れていた。issue では推論だった揺れを、測って確かめた。
- `w7` では、修正の前から列の幅は揃っていた。行の高さは揺れていた。
- 修正の後は、どの条件でも、列の幅、行の高さ、縦棒の間隔が 1 つの値になった。
- 列と行の数は、前と後で違う。保存されたフレームのない最初のウィンドウの大きさを、丸めたセルで決めるようになったからである。起動時のフォントでは、撮った画像の幅が 1180 ピクセルから 1144 ピクセルになった。ウィンドウの内側の幅では、590 pt から 572 pt である。
- 表示倍率 1 のディスプレイがないので、表示倍率が変わったときの `nvim_ui_try_resize` は、ウィンドウでは確かめていない。単体テストで、同じウィンドウが表示倍率 2 で 80 列、表示倍率 1 で 86 列になることを確かめた。

## D42 Finder と Dock から開くファイルは User autocmd で nvim に渡す

GitHub issue #81 である。Finder で見ているファイルを、GUI で開きたい場面がある。GUI は、ファイルを開く Apple Event を扱っていなかった ([D40](#d40-gui-の起動引数を-nvim-に渡さない))。

GUI はファイルを開かない。GUI はパスを、User autocmd `NeovimGuiOpen` の `data.paths` に入れて nvim に渡す。`:edit`、`:drop`、`:tabedit` のどれで開くか、作業ディレクトリを移るかは、init.lua で決める。[philosophy.md の原則](philosophy.md#原則) の 1 と 2 に合わせる。パスは msgpack の文字列として渡るので、shell にも Vim のコマンド行にも入らない。名前に何が入っていても、コードとして読まれない ([D39](#d39-fish-でも引数を変えずに渡す))。

### Apple Event の届き方

2026-12-01 に、macOS 27.0.1 で確かめた。各 1 回である。`application:openURLs:` と `applicationDidFinishLaunching:` を受け取ってファイルに記録するだけの Cocoa アプリを作った。`Info.plist` には、`LSHandlerRank` が `Alternate` の `public.item` を宣言した。Dock に出ないように、`LSUIElement` を true にした。ファイルは `open -a` で開いた。

| 状態 | 結果 |
|---|---|
| 起動していない | アプリが起動し、URL が届いた。argv は空だった。`application:openURLs:` は、`applicationDidFinishLaunching:` より前に呼ばれた |
| 起動中 | 同じプロセスに URL が届いた。新しいプロセスは起動しなかった |
| `open -n` で 2 つ目を起動しておく | 続けて開いた 2 つのファイルは、2 回とも先に起動したほうに届いた |

- GUI は、2 つ目の GUI と調整しない。Apple Event が届いた GUI が、自分の nvim に渡す。
- どちらが前面かで届く先が変わるかは、確かめていない。試したアプリは `LSUIElement` なので、前面にならない。
- Dock のアイコンへのドロップは確かめていない。Dock に出ないアプリで試したからである。Finder と Dock は同じ LaunchServices を通るので、同じように届くと考える。

### 宣言する種類

2026-12-02 に、macOS 27.0.1 で確かめた。各 1 回である。拡張子ごとに 1 行のファイルを作り、`URLResourceValues` の `contentType` で種類を読んだ。

| 種類 | ファイル |
|---|---|
| `public.text` に含まれる | `.txt`、`.md`、`.c`、`.h`、`.cpp`、`.py`、`.js`、`.tsx`、`.json`、`.toml`、`.yaml`、`.yml`、`.sh`、`.zsh`、`.swift`、`.html`、`.css`、`.csv`、`.xml`、`.sql`、`.diff`、`.patch`、`.ini`、`.log`、`Makefile`、`LICENSE`、`README` |
| `public.data` にだけ含まれるテキスト | `.rs`、`.lua`、`.vim`、`.go`、`.fish`、`.conf`、`.env`、`.lock`、`.plist`、知らない拡張子、`.gitignore`、`.zshrc`、`Dockerfile` |
| `public.data` にだけ含まれるバイナリ | `.png`、`.pdf`、`.zip` |
| `public.data` に含まれない | ディレクトリ (`public.folder`) |

- `.rs`、`.lua`、`.vim` などは、`dyn.` で始まる種類になった。macOS がその拡張子の種類を知らないからである。
- `.ts` は `public.mpeg-2-transport-stream` になった。TypeScript のファイルも、`public.text` には含まれない。

GUI は `public.data` を宣言する。テキストのファイルをすべて「このアプリケーションで開く」に出す種類は、`public.data` しかない。画像や PDF にも GUI が出るが、`LSHandlerRank` は `Alternate` なので、既定のアプリは変わらない。ディレクトリは宣言しない。

ほかに 2 つの方法を考えた。

- `public.text` だけを宣言する。`.rs` と `.lua` を開けない。
- `public.text` に、拡張子を 1 つずつ足す。知らない拡張子は開けないまま残る。拡張子の一覧も持ち続けることになる。

### init.lua より先に届く要求

GUI が起動していないときにファイルを開くと、AppKit は `app.run()` の中で `application:openURLs:` を呼ぶ。そのとき、GUI は `SetClientInfo`、`UiAttach`、`GetApiInfo` を送り終えている。そのため、`Open` はその直後に nvim に届く。

2026-12-02 に、nvim 0.12.6 で確かめた。マシンは Apple M2 Pro で、macOS 27.0.1 である。`nvim --embed --clean -n -i NONE -u init.lua` を起動し、GUI と同じ順に `nvim_set_client_info`、`nvim_ui_attach`、`nvim_get_api_info` を送った。init.lua は、`NeovimGuiOpen` の autocmd を定義する。その後に `nvim_exec_lua` を送り、`vim.v.vim_did_enter` と、見つかった autocmd の数を返させた。各 10 回である。`python3 tools/measure.py open` で測り直せる。

| `nvim_exec_lua` を送るとき | `vim_did_enter` と autocmd の数 |
|---|---|
| `nvim_get_api_info` の直後 | 10 回とも 0 と 0 |
| `nvim_get_api_info` の返事の後 | 10 回とも 1 と 1 |
| `nvim_get_api_info` の返事の後。init.lua は、autocmd を定義する前に `vim.wait(300)` を呼ぶ | 10 回とも 0 と 0 |

- nvim は、attach の直後に届いた要求を、init.lua が autocmd を定義する前に実行した。
- `GetApiInfo` の返事を待っても、init.lua が終わったとは言えない。init.lua の中で nvim がイベントを処理すると、その間に要求を実行する。GUI には、init.lua が終わったことを知る手段がない。
- そこで、パスは nvim が持つ。`open.lua` は、`vim.v.vim_did_enter` が 0 なら、`VimEnter` まで待つ。`VimEnter` は、init.lua と `-c` の後に来る。
- 同じ条件で、`open.lua` を `nvim_get_api_info` の直後に送ると、10 回とも autocmd がパスを受け取った。1 秒待ってから送ったときも、10 回とも受け取った。

ほかに、GUI がパスを持ち、`GetApiInfo` の返事の後に送る方法を考えた。上の表のとおり、init.lua がイベントを処理すると、autocmd が定義される前に届く。

### nested がない autocmd

同じ条件で、init.lua の autocmd に、受け取ったパスを `:tabedit` で開かせた。パスは、一時ディレクトリの 2 つの `.lua` ファイルである。1 つの名前には、`'`、`"`、`$(touch pwned)`、`|`、`%`、`#`、`*` を入れた。`open.lua` は、`nvim_get_api_info` の直後に送った 10 回と、1 秒待ってから送った 10 回である。

| autocmd | 開いたバッファの `filetype` |
|---|---|
| `nested = true` あり | 20 回とも、2 つとも `lua` |
| `nested = true` なし | 20 回とも、2 つとも空 |

- Vim の autocmd は、`nested` がなければ、中のコマンドが起こすイベントを起こさない。`:tabedit` が起こす `BufRead` と `FileType` も起こらない。
- GUI が `nested` を付けることはできない。autocmd を定義するのは init.lua だからである。spec.md の例は `nested = true` を付ける。
- 開いたバッファの名前は、40 回ともパスと同じだった。名前は `fnameescape` を通して `:tabedit` に渡した。nvim は init.lua のディレクトリで動かした。そこに `pwned` のファイルはできなかった。

### autocmd がないとき

`NeovimGuiOpen` の autocmd がなければ、何も起こらない。GUI の責務は、イベントを起こすところまでである。何かを開くかどうかも、init.lua が決める。`nvim_exec_autocmds` は、合う autocmd がなければ、エラーもメッセージも出さない。2026-12-02 に、nvim 0.12.6 で 3 回確かめた。3 回とも、返事のエラーは nil で、`:messages` は空で、モードは `n` のままだった。

ほかに、autocmd がなければ警告を出す案を考えた。作っている途中の版は、`nvim_get_autocmds` で autocmd を探し、なければ 61 文字の警告を `vim.notify` で出していた。この案は採らない。

- 警告が 1 行に収まらないと、nvim は hit-enter の問い合わせで止まる。人が Enter を押すまで、画面は描き直されない。途中の版を、上と同じ条件で、autocmd を定義せずに送った。80 列の grid では 10 回とも止まらず、40 列では 10 回とも止まった (`r`、`blocking`)。
- `nvim_get_autocmds` は pattern を文字列のまま比べる。そのため、pattern が `*` の User autocmd があっても、警告を出してしまう。
- 何もしないのは、[D40](#d40-gui-の起動引数を-nvim-に渡さない) で起動引数を断るのとは違う。起動引数は GUI が受け取って捨てていた。ファイルのパスは nvim に届いており、使うかどうかを init.lua が決める。

hit-enter の問い合わせで止まっている間に GUI の要求を処理するかは、nvim の版で違う。nvim 0.12.6 と 0.12.7 は、Enter が押されるまで処理しない。nvim 0.13.0 は、待つ間も処理し、Enter の後に描き直す。0.13.0 の news.txt にも、この変化が書いてある。そのため、要求を処理しないことは、警告を出さない理由から外した。

2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で確かめた。nvim は、Homebrew の 0.13.0 と、公式の release の 0.12.7 (macOS arm64) である。

- nvim は、`tools/golden/golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、GUI と同じ要求とフックで 40x8 で attach した。`NeovimGuiOpen` の autocmd は、受け取ったパスをバッファの行にする。
- 問い合わせは、61 文字の `:echo` を `nvim_input` で打って出すか、61 文字の `vim.notify` を `nvim_exec_lua` で送って出した。各版で、それぞれ 10 回である。
- 問い合わせの後に、`nvim_get_mode`、`Open`、`nvim_ui_try_resize(50, 8)` を送った。1 秒ずつ返事を待ってから、Enter を送った。
- 0.12.7 は、20 回とも `blocking` が true で、`Open` と `nvim_ui_try_resize` に返事をしなかった。どちらも、Enter の後に実行した。
- 0.13.0 は、20 回とも `blocking` が false で、`Open` と `nvim_ui_try_resize` に返事をした。バッファの行と grid の大きさは、20 回とも Enter の後の `flush` で変わった。それまでの `flush` には、`grid_line` も `grid_resize` もなかった。
- `-- More --` の問い合わせでは、0.13.0 でも `blocking` が true だった ([D30](#ファイルの監視で読み直す))。

## D43 ハイライトの属性は nvim の TUI と同じ範囲で描く

GitHub issue #68 で、`conceal` の文字が画面に出ると報告があった。GUI は `hl_attr_define` の `conceal` を読み捨てていた。`overline`、`underdouble`、`underdotted`、`underdashed`、`standout`、`blend` も読み捨てていた。

terminal の中の nvim では、nvim の TUI が属性を SGR に変え、terminal がそれを描く。GUI は、この組み合わせと同じ範囲で描く ([philosophy.md](philosophy.md#何を作るのか))。terminal は、この GUI の前に使っていた WezTerm と、Ghostty、kitty を見た。2026-12-02 に、次の版のソースを読んで確かめた。

| ソース | 版 |
|---|---|
| Neovim | v0.12.6 (`779c369`) |
| WezTerm | `b65608c` |
| Ghostty | `69722b9` |
| kitty | `fc466b3` |
| oil.nvim | `d3733d9` |

以下の行番号は、この版のものである。

### 下線の種類

- nvim の TUI は、terminal が下線の種類を受け付けないとき、`underdouble`、`underdotted`、`underdashed` を普通の下線で描かせる。`src/nvim/tui/tui.c` の 784 行目から 790 行目で確かめた。
- GUI も、3 つを `underline` として読む。二重線、点線、破線の形は作らない。
- nvim は、1 つの hl に下線の種類を 1 つだけ持つ。`hl_attr_define` も、`underline`、`undercurl`、`underdouble`、`underdotted`、`underdashed` のうち 1 つだけを送る。`src/nvim/highlight.c` の 935 行目の `switch` で確かめた。
- そのため、`underline` として読んでも、`undercurl` と一緒に true になることはない。

nvim 0.12.6 を `--clean -n -i NONE --headless` で起動し、`nvim_set_hl` で下線の種類を 2 つか 3 つ渡した。`nvim_get_hl` で読み返すと、どれも 1 つだけが残った。3 回とも同じ結果だった。

| `nvim_set_hl` に渡した種類 | 残った種類 |
|---|---|
| `underline`、`undercurl`、`underdouble` | `underdouble` |
| `underline`、`underdotted` | `underdotted` |
| `undercurl`、`underdashed` | `underdashed` |

### standout

- nvim は、ドキュメントにない `standout` も `hl_attr_define` で送る。`highlight.c` の 958 行目で確かめた。
- nvim の TUI は、`standout` を terminfo の standout で描かせる。nvim が持つ Ghostty と xterm-256color の terminfo は、standout を reverse と同じ SGR 7 にする。`src/nvim/tui/terminfo_builtin.h` の 136 行目と 1378 行目で確かめた。
- GUI も、`standout` を `reverse` として読む。両方が true でも、前景色と背景色は 1 回だけ入れ替える。terminfo も、SGR 7 を 1 回だけ送る。

### conceal

- nvim の TUI は、`conceal` を terminfo の secure mode で伝える。`tui.c` の 843 行目で確かめた。Ghostty と xterm-256color の terminfo では、secure mode は SGR 8 である。
- WezTerm は、SGR 8 の文字の字形だけを描かない。`wezterm-gui/src/termwindow/render/screen_line.rs` の 644 行目で確かめた。下線、取り消し線、上線は、字形とは別の形で描く。
- Ghostty は、xterm に合わせて、文字と装飾の両方を描かない。`src/renderer/generic.zig` の 3233 行目から 3243 行目で確かめた。
- kitty は SGR 8 を読まない。`kitty/cursor.c` の `cursor_from_sgr` に 8 がない。
- GUI は、WezTerm と同じく、文字だけを描かない。背景と、下線などの線は描く。GUI の前に使っていた terminal が WezTerm だからである。
- カーソルの `Block` の中でも、文字を描き直さない。描き直すかどうかは、bold と italic と同じく、セルの hl で決める。

### overline

- nvim の TUI は、`overline` を SGR 53 で伝える。`tui.c` の 846 行目で確かめた。
- Ghostty は、上線をセルの上端に、前景色で描く。`src/font/sprite/draw/special.zig` の `overline` と、`generic.zig` の 3277 行目で確かめた。太さは下線と同じである (`src/font/Metrics.zig` の 318 行目)。
- WezTerm も、上線をセルの上端に、下線と同じ太さで描く。`wezterm-gui/src/glyphcache.rs` の 1312 行目から 1323 行目で確かめた。
- WezTerm の上線の色は、下線の色である。WezTerm は、下線、取り消し線、上線を 1 つの形にまとめ、下線の色で塗るからである。
- GUI は、上線をセルの上端に、下線と同じ太さで、前景色で描く。GUI の取り消し線も前景色なので、同じ色の規則にする。

### カーソルの blend

- nvim の TUI は、カーソルの hl の `blend` が 100 なら、カーソルを隠す。`tui.c` の 1389 行目で確かめた。100 より小さい値は使わない。
- oil.nvim の確認ウィンドウは、この規則でカーソルを隠す。`blend` が 100 の `OilPreviewCursor` を作り、`guicursor` を `a:OilPreviewCursor/OilPreviewCursor` にする。`lua/oil/util.lua` の 620 行目から 623 行目で確かめた。
- GUI は `blend` を読んでいなかったので、確認ウィンドウでもカーソルを描いていた。
- GUI も、`Ui::cursor_hl` の `blend` が 100 なら、カーソルを描かない。

### 描かない属性

- `blink` は描かない。点滅には、タイマーと定期的な描き直しが要る。[philosophy.md](philosophy.md#やらないこと) は、アニメーションを作らないと決めている。Ghostty も、`blink` を読むが描かない。`src/renderer` はこの印を使わない。
- `altfont` は描かない。nvim の TUI は SGR 11 を送るが、3 つの terminal はどれも元のフォントで描く。WezTerm は、`term/src/terminalstate/mod.rs` の 2824 行目で `Sgr::Font` を無視する。Ghostty の `src/terminal/sgr.zig` と kitty の `cursor_from_sgr` は、11 を読まない。
- grid のセルの `blend` は使わない。nvim の TUI は、カーソルのほかでは `blend` を使わない。`winblend` と `pumblend` は、nvim の compositor が下の色と混ぜてから送る。`src/nvim/ui_compositor.c` の 436 行目から 451 行目で確かめた。
- `url` は描かない。最初の理由は、リンクはマウスで開くもので、[philosophy.md](philosophy.md#やらないこと) がマウス操作を作らないと決めていたことである。
- [D68](#d68-マウスはnvim-が-mouse_on-を送っている間だけ送る) でマウスの操作を nvim に送ることにした後も、GUI が `url` のセルをクリックで開くことは、マウスの操作の意味を決めることなので、GUI はしない。リンクは、nvim の `gx` と右クリックのメニューで開ける ([リンクを開く](#リンクを開く))。OSC 8 のリンクは、init.lua が GUI に URL を尋ねて開く ([D69](#d69-osc-8-のリンクはinitlua-が-gui-に-url-を尋ねて開く))。
- マウスの操作を送ることにした後も、`url` で見た目を変えない。リンクの見た目は、リンクを出すアプリが決めている。2026-12-12 に、nvim 0.13.0 の `:terminal` で動く Claude Code 2.1.345 を見た。下の欄の PR のリンクの hl は、`url` と一緒に `underline` と前景色を持っていた。1 回確かめた。
- リンクがクリックで開くかどうかは、init.lua が決める ([D69](#d69-osc-8-のリンクはinitlua-が-gui-に-url-を尋ねて開く))。GUI が `url` のセルに印を付けると、開かないリンクにも印が付く。
- nvim は、ドキュメントにない `nocombine`、`fg_indexed`、`bg_indexed` も送る (`highlight.c` の 986 行目、1003 行目、1007 行目)。
- `nocombine` は、nvim の TUI も使わない。
- `fg_indexed` と `bg_indexed` は使わない。nvim の TUI は、このとき RGB の代わりに terminal のパレットの番号を送る。`tui.c` の 876 行目と 893 行目で確かめた。GUI にはパレットがないので、RGB を使う。
- `font` は描かない。nvim 0.13.0 は、`nvim_set_hl` に `font` のキーを足し、`hl_attr_define` の `rgb_attr` に `font` の名前を入れて送る (v0.13.0 の `src/nvim/highlight.c` の 1053 行目)。v0.13.0 の `src/nvim/tui/tui.c` は、`font` を読まない。GUI は、セルの幅と高さを `guifont` の 1 つのフォントで決めるので、別のフォントでは文字がセルに合わない。`font` は大きさの属性ではないので、[D50](#d50-倍率の印はext_hlstate-で届くグループの名前で伝える) の名前の規約は変わらない。
	- 2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で確かめた。nvim は `golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、GUI と同じ要求で attach した。3 回測り、どれも同じだった。
	- `nvim_set_hl(0, 'Foo', {fg = '#ff0000', font = 'Menlo'})` の `rgb_attr` は、`{foreground = 16711680, font = 'Menlo'}` だった。
	- core は、知らないキーとして `font` を読み飛ばす。`Foo` のセルの `Ui::hl` は、`font` のない `{fg = '#ff0000'}` のグループのセルと同じ `HlAttr` だった。

## D44 斜線もフォントの字形でなく線で描く

GitHub issue #79 で、斜線 `╱` U+2571、`╲` U+2572、`╳` U+2573 も、ほかの罫線と同じく GUI が描く線にすることを取り上げた。[D38](#d38-罫線はフォントの字形でなく矩形と弧で描く) では、斜線はフォントの字形のまま描いていた。

- 斜線の字形も、セルより低い。issue では、2026-12-01 に CoreText で測った。PlemolJP Console NF Medium 12 pt の `╱` の高さは 12.792 pt だった。行の高さは、`linespace` 0 で 14.1 pt、`linespace` 2 で 16.1 pt である。
- 字形の線の太さは、隣に並ぶ GUI の線の太さと合わない。

issue では、ほかの 7 つのターミナルのソースを読んだ。どれも斜線を自前で描き、セルの角から角へ線を引く。

| ターミナル | 描き方 |
|---|---|
| WezTerm | Skia のパス。`custom_block_glyphs` の既定は true |
| kitty | 列ごとに縦に塗る線を、斜めの分だけ太くする (`diagonal_thickness`) |
| Ghostty | 線の両端を、傾きを保って、角の外へ半ピクセル延ばす |
| Alacritty | セルより上下に高い画像に、セルの右端の先まで線を引く。`builtin_box_drawing` の既定は true |
| Windows Terminal | 細線。`builtinGlyphs` の既定は true |
| iTerm2 | 7 × 7 の格子の上の Bezier のパス |
| foot | pixman の台形 |

GUI も、斜線を自前で描く ([spec.md の罫線](spec.md#罫線-r411))。形は、弧の曲がった部分と同じく、CoreGraphics で描いて atlas に入れる。[D41](#d41-セルの幅と高さを整数ピクセルにする) でどのセルも同じ大きさになったので、形は線を引く横幅ごとに 1 つで済む。

線の太さは、細線の太さ `t` を、線に垂直な向きに測った値にする。

- kitty の調整は、kitty の描き方を埋め合わせるためのものである。kitty は、列ごとに、線の上下に縦に `t` ピクセルを塗る。そのままでは、線に垂直な太さは、`t` を `√(1 + m²)` で割った値になる。`m` は線の傾きである。kitty は、太さに `√(1 + m²)` を掛けて、垂直な太さを `t` に戻す。
- CoreGraphics の線の幅は、はじめから線に垂直な向きに測る。幅 `t` で引けば、kitty と同じ太さになる。弧の線も、幅 `t` で引いている。
- 線に垂直な太さが同じなら、長さあたりのインクの量は、縦線と横線と同じである。

線は、セルの左端と右端だけで切り、上端と下端では切らない。

- 斜めに隣り合う 2 つのセルの斜線は、同じ直線の上にある。角の近くでは、線の帯の一部が、角を囲む 4 つのセルのうち、残りの 2 つに入る。`╱` では、左下のセルの真上のセルと、右上のセルの真下のセルである。
- セルの中で切ると、この部分はどのセルも描かない。そのため、線は角で細くなる。Menlo 12 pt と表示倍率 2 では、セルは 14 × 28 ピクセルで、`t` は 2 ピクセルである。このとき、角ごとに 1.25 平方ピクセルの三角形が 2 つ欠ける。行の境目に接する上と下の画素の行では、線のインクが約 61% になる。どちらも計算である。インクの割合は、線をセルの上端と下端で切るように一時的に変えた CoreGraphics の画像でも、1 回測った。境目に接する 2 行は、2.236 ピクセルのうち 1.369 ピクセルで、61% だった。
- 線の端を角の外へ延ばしても、セルの中で切るなら、欠ける三角形は小さくなるだけで、なくならない。
- 上端と下端で切らなければ、角の近くの帯は、左の列にある部分を左のセルが、右の列にある部分を右のセルが描く。2 つのセルが描く範囲は重ならず、合わせると切れ目のない帯になる。Alacritty も、上下に高い画像に、セルの右端の先まで線を引く。
- 代わりに、隣に斜線がなくても、線は角の近くで上と下の行に少しはみ出す。上の Menlo の例では、はみ出す部分は高さ約 2.2 ピクセル、幅約 1.1 ピクセルの三角形で、面積は 1.25 平方ピクセルである。フォントの字形も、セルの外にはみ出すことがある (D38)。

全角の斜線も、2 セル分の横幅の角を結ぶ。

- nvim 0.12.6 は、`ambiwidth=double` のとき、斜線の 3 文字も 2 セルで送る。2026-12-02 に、`--clean -n -i NONE` で起動し、`strdisplaywidth()` で 1 回数えた。罫線の 128 文字のうち、2 セルは 112 文字だった。
- 弧のように 1 セル分の形を使うと、2 セルずつずれて並ぶ斜線は、角でつながらない。
- そのため、斜線の形は、線を引く横幅で変わる。atlas は、弧と斜線の形を、セルの文字でなく形をキーにして入れる ([spec.md の atlas](spec.md#atlas))。セルの文字をキーにすると、同じ文字の半角と全角の形を分けられないからである。弧も、同じ形のキーに移した。

修正の前と後で、実際のウィンドウの画素を数えた。条件は次のとおりである。

- 2026-12-02 に、macOS 27.0.1、表示倍率 2 で、GUI を `run_inactive` で起動した。自分のウィンドウを `CGWindowListCreateImage` で撮った。
- nvim 0.12.6 を `--clean -n -i NONE` で起動した。
- 既定の色は、前景色 `#ffffff`、背景色 `#000000` にした。画素の緑の値を 255 で割った値を、線の濃さとした。
- 1 行目は空けた。その下に、`╱` と `╲` を 4 行の山の形に並べた。`╱` は 1 行上がるごとに 1 セル右に置き、`╲` は 1 行下がるごとに 1 セル右に置いた。`ambiwidth=double` では、2 セルずつずらした。その下に、`╳` を 2 行 4 列並べた。
- セルの境目は、セルの背景を市松模様に塗った画面で、色が変わる位置から求めた。`firstRectForCharacterRange` が返すセルの矩形と一致することも確かめた。
- 同じ山の斜線が行の境目で接する 6 か所で、境目から 4 分の 1 セル以内の画素の行を調べた。各行で、2 つのセルの列の濃さを足した。セルの中ほどの行の和の中央値を基準にし、その 50% に満たない行を、途切れた行として数えた。
- 線の太さは、セルの中ほどの行の和に `h / √(w² + h²)` を掛けて、線に垂直な太さに直した値である。
- 各条件で、前と後に 2 回ずつ撮った。2 回の画素は、どの条件でも同じだった。

| `guifont` | `linespace` | `ambiwidth` | 途切れた行 (前) | 途切れた行 (後) | 太さ (前) | 太さ (後) | `│` の幅 |
|---|---|---|---|---|---|---|---|
| `PlemolJP Console NF Medium:h12:w7` | 2 | `single` | 42 | 0 | 1.53 | 1.00 | 1 |
| `PlemolJP Console NF Medium:h12` | 0 | `single` | 18 | 0 | 1.52 | 1.00 | 1 |
| 起動時のフォント (Menlo 12 pt) | 0 | `single` | 0 | 0 | 1.87 | 2.00 | 2 |
| 起動時のフォント (Menlo 12 pt) | 2 | `single` | 12 | 0 | 1.91 | 2.00 | 2 |
| `PlemolJP Console NF Medium:h12:w7` | 2 | `double` | 42 | 0 | 1.26 | 1.00 | 1 |

- 太さと `│` の幅は、ピクセル数である。
- 修正の後は、境目の近くのどの行も、基準の 99.6% 以上の濃さがあった。
- 修正の後の線の太さは、どの条件でも、`│` の幅と 0.003 ピクセル以内で一致した。
- 各行の線の中心と、角を結ぶ直線との距離も測った。最大は、前は条件ごとに 0.67 から 6.98 ピクセル、後は 0.52 ピクセル以下だった。後の最大は、どれも山の頂点か両端の画素の行で出た。この測り方は頂点で線を切るので、そこでは中心が太さの半分ほどずれる。
- 前の `ambiwidth=double` では、字形は 2 セルの中で 1 セル分ほどの幅しかなかった。そのため、斜線は隣の斜線の方を向かず、中心は最大 6.98 ピクセル離れていた。
- 山の上の空けた行に出た濃さの和は、前は Menlo の `linespace` 0 だけが 3.72 (8 画素) だった。後は、どの条件でも 0.51 から 2.71 (2 から 8 画素) だった。後のはみ出しは、山の頂点で `╱` と `╲` が接する角である。2 本の線をセルの上端で切らないので、角が上の行に出る。
- `╳` は、この数え方では調べていない。2 本の線が角で重なるので、つながっていても基準より薄い行が出るからである。撮った画像では、修正の後の `╳` は、上下左右のセルの `╳` と角でつながり、菱形の格子になった。これは目で確かめた。

## D45 atlas の形はどれもペンの位置から置く

atlas の形は、baseline 上のペンの位置から形の左上までのずれを持つ。[D44](#d44-斜線もフォントの字形でなく線で描く) で斜線を足した後、このずれの原点は、形によって 3 通りあった。

- フォントの字形は、ペンの位置から測る。
- 波線と斜線は、セルの左上から測る。
- 弧の曲がった部分は、ずれを使わない。frame が、帯の位置から正方形を置く。

原点が違うので、形を置く処理も、形ごとに分かれていた。原点を取り違えても、型では防げない。たとえば、斜線の形を文字の置き方で置くと、baseline の分だけ下にずれる。

GUI は、どの形も、フォントの字形と同じく、送り幅とペンの位置からのずれで表す ([spec.md のセルの位置](spec.md#セルの位置))。

- フォントの字形は、もともとどの位置も表せる。セルの外にはみ出す形も表せる。
- GUI が描く形の送り幅を、形を描く横幅にすると、ペンは横幅の左端に来る。セルの左上から測った位置から baseline を引けば、ペンの位置からのずれになる。そのため、GUI が描く形も、この表し方でそのまま表せる。
- 弧の正方形の位置は、帯の位置で決まる。帯の位置は、線を引く横幅で変わる。そこで、弧のキーにも横幅を足した。

原点をセルの左上にそろえる方法も考えた。フォントの字形は、送り幅の中央を横幅の中央に合わせるので、セルの左上からの位置は、1 セルか 2 セルかで変わる。そのため、字形のキーにも横幅を足すことになる。ペンの位置にそろえれば、字形のキーは変わらない。

変更の前と後で、frame を作る時間を測った。条件は次のとおりである。

- 2026-12-02 に、Apple M2 Pro で、release ビルドの `frame::build` を測った。nvim は使っていない。
- atlas は実物で、フォントは Menlo 12 pt、表示倍率は 2 である。セルは 14 × 28 ピクセルである。
- grid は 80 × 24 で、2 通りにした。1 つは、どのセルも `╭╮╯╰╱╲` のどれかで、どのセルにも波線を付けた。もう 1 つは、波線のない英数字だけである。
- atlas に形を入れてから、200 回の `build` を 21 回測り、1 回あたりの時間の中央値を求めた。
- 前と後を交互に 5 回ずつ測った。1 分間の load average は、1.52 から 1.56 だった。
- 表の値は、5 回の中央値の中央値である。括弧の中は、5 回の中央値の範囲である。

| grid | 前 | 後 |
|---|---|---|
| 弧と斜線と波線 | 93.9 µs (92.6 から 94.0) | 109.2 µs (108.3 から 109.4) |
| 英数字 | 57.5 µs (56.7 から 58.5) | 57.6 µs (57.5 から 58.5) |

- 弧と斜線と波線の grid は、15 µs (16%) 遅くなった。前と後の範囲は重ならない。
- 英数字の grid は、変わらなかった。フォントの字形を置く処理は変えていないからである。
- 内訳は、形ごとの grid を試作して測った。各 1 回で、ばらつきは記録していない。
- 弧は 1 つあたり約 10 ns、斜線は約 5.5 ns 遅くなった。波線は変わらなかった。
- 弧の約 4 ns は、キーに横幅を足したので、HashMap がハッシュにかけるバイトが増えた分である。横幅をハッシュにかけない試作で、弧だけの grid は 99.2 µs から 91.5 µs に戻った。
- 残りの約 5 ns は、`place` の計算である。斜線を前の置き方に戻す試作で、斜線だけの grid は 81.0 µs から 71.2 µs に戻った。`place` に 5 ns かかる理由は、確かめていない。

GUI は、この差を受け入れる。

- 差が出るのは、画面全体を弧と斜線で埋めたときである。それでも、120 Hz の 1 フレーム 8.3 ms の 0.18% である。
- ふつうの画面では、弧と斜線は枠の角にしか出ない。たとえば、浮動ウィンドウ 4 つの角の弧 16 個では、差は約 0.16 µs である。これは、上の 1 つあたりの時間からの計算である。
- 形を置く処理が 1 つになることを、この差より重く見る。

## D46 今の atlas に入らない形も、空にするまで覚える

GitHub issue #66 で、atlas の空きが足りないと、同じ形を何度もラスタライズすると報告があった。

atlas が一杯になると、GUI は atlas を空にしてフレームを作り直す ([spec.md の atlas](spec.md#atlas))。作り直す前の `frame::build` では、今の atlas に入らない形を覚えなかった。そのため、まだ覚えていない文字のセルごとに、形をラスタライズして捨てた。同じ文字が 100 セルにあれば、100 回ラスタライズした。

一杯になるフレームの `frame::build` を、3 つの方法で測った。

- 今の方法。入らない形を覚えない。
- 覚える方法。入らない形を、atlas を空にするまで覚える。
- 打ち切る方法。atlas が一杯になった後は、覚えていない形をラスタライズしない。

条件は次のとおりである。

- 2026-12-02 に、Apple M2 Pro、macOS 27.0.1、rustc 1.95.0 で、release ビルドの `frame::build` を測った。nvim は使っていない。
- atlas は実物で、フォントは Menlo 12 pt、表示倍率は 2 である。grid は 200 × 60 である。
- atlas には、CJK 統合漢字拡張 A と B の文字を、入らない文字が出るまで入れた。docs/ は、これらの文字を使わない。その後、一杯の印だけを消した。
- grid は 3 通りにした。
  - decisions.md の日本語の 1 画面である。キーは 371 種類ある。その前の 1 画面を先に描いて、atlas に入れておいた。前の画面にないキーは 112 種類である。
  - 同じ日本語の 1 画面である。前の画面は描かない。
  - どの全角のセルも「鬱」の画面である。
- 1 回の測定では、atlas を作って上の手順で一杯の手前にし、`frame::build` を 1 回測った。その後、atlas を空にして作り直す時間も測った。
- 3 つの方法を交互に 7 回ずつ測った。この 21 回を 3 回繰り返した。ラスタライズの回数も数えた。
- 1 分間の load average は、1 回目の開始時が 9.8、2 回目と 3 回目が 5.4 から 5.7 だった。2 回目と 3 回目の中央値の差は、どの値も 0.2 ms 以内だった。
- 表の値は、3 回目の 7 回の中央値である。括弧の中は、その 7 回の範囲と、ラスタライズの回数である。作り直しは、3 つの方法の 21 回の中央値である。
- 計測のコードは一時的なもので、コミットしていない。

| grid | 今の方法 | 覚える方法 | 打ち切る方法 | 空にした後の作り直し |
|---|---|---|---|---|
| 前の画面を描いた日本語 | 1.99 ms (1.96 から 5.36、364 回) | 1.04 ms (1.01 から 1.33、112 回) | 0.32 ms (0.32 から 0.37、1 回) | 2.11 ms (1.99 から 2.64) |
| 日本語だけ | 21.67 ms (21.53 から 22.39、6959 回) | 1.78 ms (1.63 から 1.96、370 回) | 0.30 ms (0.28 から 0.30、1 回) | 2.00 ms (1.93 から 2.32) |
| 「鬱」だけ | 21.64 ms (21.57 から 21.85、6000 回) | 0.22 ms (0.22 から 0.24、1 回) | 0.21 ms (0.20 から 0.23、1 回) | 0.25 ms (0.25 から 0.28) |

- 時間は、ラスタライズの回数でほぼ決まる。日本語だけの grid では、6959 回で 21.67 ms なので、1 回は約 3.1 µs である。
- 1 回のラスタライズを 1000 回の平均で測ると、「鬱」は 3.6 µs、「a」は 2.3 µs だった。
- 前の画面を描いた日本語の grid が、一杯になるときの普通の画面に近い。この grid では、atlas は最初の新しい全角の文字で一杯になるので、重複は最も多くなる。それでも、重複は約 1 ms で、120 Hz の 1 フレーム 8.3 ms の約 12% である。
- 同じ文字が多い画面では、一杯になるフレームが 21 ms 延びる。120 Hz で約 2.6 フレーム分である。
- どの場合も、重複が起きるのは、atlas が一杯になる 1 フレームだけである。
- 一杯になる頻度は測っていない。[D31](#d31-キーが-65536-個以上あれば描かない新しいキーは覚えない) によれば、Menlo 12 pt、表示倍率 2 の atlas には、漢字の形が約 6000 個入る。そのため、空にしてから数千種類の新しい形が出るまで、一杯にならない (推測)。

GUI は、今の atlas に入らない形も、空にするまで覚える。

- 形を入れる位置は、atlas を空にするまで、右と下にしか進まない。そのため、今の atlas に入らない形は、空にするまで入らない。覚えても、描く形は変わらない。
- 変更は、`Atlas::pack` で、入らない形を覚えずに戻る 1 行を消すだけである。
- キーが 65536 個以上あるときは、入らない新しい形も覚えない。D31 のとおり、描かない新しいキーは覚えないからである。
- 打ち切る方法は、前の画面を描いた日本語で、さらに 0.7 ms 速い。ただし、一杯の atlas にまだ入る小さな形も描かなくなる。preedit は一杯の atlas に描くことがあるので、描く文字が変わり、spec.md の preedit の規則も変わる。一杯になる 1 フレームの 0.7 ms のために、描くものは変えない。

## D47 複数の文字からなるセルは NFC に正規化して描く

コードベース全体の見直しで、濁点を分けて持つ文字がずれて描かれることを見つけた。macOS のファイル名は、「が」を「か」と結合用の濁点 (U+3099) の 2 文字で持つことがある。Unicode の NFD という形である。nvim は、この 2 文字を 1 つのセルに入れて送る。

nvim 0.12.6 を `--clean -n -i NONE --headless` で起動し、行に「か」、U+3099、`x` を入れた (1 回)。`screenchars()` が返したセルは、`[12363, 12441]`、`[0]`、`[120]` だった。

GUI は shaping をしない。セルの文字が複数の文字からなるときは、各文字の形を送り幅の順に並べていた。この規則で、濁点を分けたセルは次のように描かれた。

- Hiragino Sans は、結合用の濁点にも 1 文字分の送り幅を持つ。そのため、セルの送り幅が 2 倍になった。Menlo の結合用のアクセント (U+0301) も同じである。
- 形は、送り幅の中央を横幅の中央に合わせて置く。そのため、「か」は左にずれ、左隣のセルに重なった。
- 濁点は「か」の右に離れた。Hiragino Sans W3 の U+3099 の形は、12 pt で、原点から右に 0.02 から 3.22 pt の位置にあるからである。
- `guifont` のフォントに「が」があっても、U+3099 がなければ、セル全体を CoreText が選んだフォントで描いた。

2026-12-02 に、Apple M2 Pro、macOS 27.0.1 で、`Font::rasterize` が返す形を、正規化の前と後で比べた。表示倍率は 2 である。結果は実行で変わらないので、各 1 回とした。nvim は使っていない。「形の位置」は、形の左端と右端を、形を置く横幅の左端から測ったピクセル数である。

| `guifont` | セルの文字 | 描くフォント | 字形の数 | 送り幅 | 形の位置 |
|---|---|---|---|---|---|
| Menlo 12 pt | が | Hiragino Sans W3 | 1 | 24 | 2 から 27 |
| Menlo 12 pt | か、U+3099 (前) | Hiragino Sans W3 | 2 | 48 | -9 から 22 |
| Menlo 12 pt | か、U+3099 (後) | Hiragino Sans W3 | 1 | 24 | 2 から 27 |
| Menlo 12 pt | é | Menlo | 1 | 14.4 | 0 から 15 |
| Menlo 12 pt | e、U+0301 (前) | Menlo | 2 | 28.9 | -7 から 20 |
| Menlo 12 pt | e、U+0301 (後) | Menlo | 1 | 14.4 | 0 から 15 |
| Menlo 12 pt | 한 | Apple SD Gothic Neo | 1 | 20.8 | 3 から 26 |
| Menlo 12 pt | U+1112、U+1161、U+11AB (前) | Apple SD Gothic Neo | 3 | 62.3 | -15 から 43 |
| Menlo 12 pt | U+1112、U+1161、U+11AB (後) | Apple SD Gothic Neo | 1 | 20.8 | 3 から 26 |
| PlemolJP Console NF Medium 12 pt | が | PlemolJP Console NF Medium | 1 | 25.3 | 1 から 26 |
| PlemolJP Console NF Medium 12 pt | か、U+3099 (前) | Hiragino Sans W4 | 2 | 48 | -11 から 21 |
| PlemolJP Console NF Medium 12 pt | か、U+3099 (後) | PlemolJP Console NF Medium | 1 | 25.3 | 1 から 26 |
| PlemolJP Console NF Medium 12 pt | é | PlemolJP Console NF Medium | 1 | 12.7 | 0 から 13 |
| PlemolJP Console NF Medium 12 pt | e、U+0301 (前) | PlemolJP Console NF Medium | 2 | 12.7 | 0 から 17 |
| PlemolJP Console NF Medium 12 pt | e、U+0301 (後) | PlemolJP Console NF Medium | 1 | 12.7 | 0 から 13 |

- セルは、Menlo 12 pt で 14 × 28 ピクセル、PlemolJP Console NF Medium 12 pt で 13 × 28 ピクセルである。全角文字の横幅は、28 ピクセルと 26 ピクセルである。
- 正規化の前は、どちらのフォントでも、「か」の形が「か」だけのセルより 12 ピクセル左にあった。
- PlemolJP Console NF Medium の U+0301 は送り幅が 0 なので、`e` はずれなかった。アクセントは `e` の右端に寄った。
- 正規化の後は、合成した文字のセルと同じ形になった。大きさ、位置、送り幅、全画素が一致した。「がぎぐぱデé한」の 7 文字を、2 つのフォントで確かめた。

ウィンドウの画像でも確かめた。条件は次のとおりである。

- GUI は `run_inactive` で起動し、自分のウィンドウを `CGWindowListCreateImage` で撮った。表示倍率は 2 である。
- nvim 0.12.6 を `--clean -n -i NONE` で起動し、`guifont` を `Menlo:h24` にした。
- 行 0 に、濁点、半濁点、アクセントを分けた「がぎぐぱデータé」を入れた。行 1 に、合成した同じ文字を入れた。
- 2 つの行の、列 5 から右の画素を比べた。修正の前と後で 1 回ずつ撮った。

| | 2 つの行で違う画素 |
|---|---|
| 修正前 | 5568 |
| 修正後 | 0 |

GUI は、複数の文字からなるセルを、字形を探す前に NFC に正規化する ([spec.md の書体と装飾](spec.md#書体と装飾-r44-r54))。

- 正規化には、`NSString` の `precomposedStringWithCanonicalMapping` を使う。依存は増えない。
- 1 文字のセルは正規化しない。NFC は、互換漢字を別の文字に変えるからである。U+FA19 は U+795E の「神」になる。Hiragino Sans W3 と PlemolJP Console NF Medium では、この 2 つは形が違った。
- atlas のキーは、正規化の前のセルの文字のままである。正規化するのは、キーがないセルの形を初めて作るときだけである。
- 正規化は、1 回 0.47 µs だった。release ビルドで、「か」と U+3099 の正規化 10000 回の平均を 21 回測り、中央値を求めた。これを 3 回繰り返した。3 回の中央値は 0.47 から 0.48 µs で、63 回の範囲は 0.47 から 0.64 µs だった。1 分間の load average は 6.3 だった。ラスタライズは 1 回 2.3 から 3.6 µs である ([D46](#d46-今の-atlas-に入らない形も空にするまで覚える))。
- 合成した文字がない並びは、今までどおり並べて描く。たとえば、「か」と結合用の半濁点 (U+309A) である。このセルでは、「か」は左にずれたままになる。
- CoreText の shaping で描く方法は選ばなかった。合成した文字がない並びも正しく置けるが、字形ごとの位置とフォントを受け取る処理が要る。困る並びが見つかってから考える。
- 結合用の文字の送り幅を 0 として扱う方法も選ばなかった。「か」はずれなくなるが、濁点は「か」の右に離れたままである。

CoreText の shaping で描かない判断は、[D53](#d53-1-つのセルの文字はcoretext-の-ctline-で並べて描く) で見直した。

## D48 release ビルドは LTO で作る

コードベース全体の見直しで、release ビルドが `crates/core` の関数を `crates/app` に展開していないことを見つけた。`frame::build` は、セルごとに `Ui::cell` と `Ui::hl` を呼ぶ。どちらも `crates/core` の関数で、呼ぶのは `crates/app` である。LTO を使うと、コンパイラは crate をまたいで関数を展開できる。

`nm` で、GUI の実行ファイルに関数として残った `Ui` のメソッドを調べた。今のビルドには、`Ui::cell`、`Ui::cursor_shape`、`Ui::handle`、`Ui::hl`、`Ui::new` が残っていた。`lto = true` のビルドには、`Ui::cell` だけが残っていた。

main が nvim の出力に使う時間を、3 つのビルドで測った。

- 今のビルド。`[profile.release]` を書かない。
- `lto = "thin"` のビルド。
- `lto = true` のビルド。

条件は次のとおりである。

- 2026-12-02 に、Apple M2 Pro、macOS 27.0.1、rustc 1.95.0、nvim 0.12.6 で測った。
- 先に、nvim が stdout に書くバイト列を 1 回記録した。nvim は `nvim::spawn` から `--clean -n -i NONE` で起動し、200 × 60 で attach した。`crates/app/src/frame.rs` を開き、`<C-d>`、`<C-e>`、`<C-d>`、`<C-y>` を順に繰り返して 200 個のキーを送り、最後に `gg` を送った。キーを 1 つ送るたびに、次の `flush` を待った。記録は 241218 バイトで、`flush` を 202 個含む。
- 測ったのは、release ビルドの一時的な単体テストである。どのビルドも同じ記録を読む。測る間、nvim は動かさない。
- 「適用」は、記録の全体を `rpc::Decoder` と `Ui::handle` に通す時間である。40 回の平均である。
- 「フレーム」は、記録を適用し終えた `Ui` から `frame::build` を 1 回呼ぶ時間である。300 回の平均である。atlas は実物で、フォントは起動時のフォント、表示倍率は 2 である。形はすべて atlas に入っている。インスタンスは 1384 個である。
- 「flush ごと」は、記録を適用しながら `flush` のたびに `frame::build` を呼ぶ時間を、`flush` の数で割った値である。5 回の平均である。
- 3 つのビルドを交互に 10 回ずつ動かした。表の値は 10 回の中央値で、括弧の中は範囲である。
- 1 分間の load average は、始めが 8.5、終わりが 6.9 だった。同じマシンでほかの作業が動いていた。その前に、load average が 20 から 21 のときにも 7 回ずつ測った。フレームと flush ごとの中央値は、2 回の測定の差が 4.1 µs 以内だった。
- 計測のコードは一時的なもので、コミットしていない。

| 測ったもの | 今のビルド | `lto = "thin"` | `lto = true` |
|---|---|---|---|
| 適用 | 6.88 ms (6.82 から 7.02) | 6.73 ms (6.38 から 6.78) | 6.53 ms (6.41 から 7.48) |
| フレーム | 167.3 µs (165.7 から 172.0) | 131.4 µs (129.9 から 137.4) | 122.4 µs (117.7 から 126.5) |
| flush ごと | 216.8 µs (215.1 から 221.8) | 181.1 µs (177.7 から 195.5) | 165.5 µs (164.2 から 178.0) |

- `lto = true` で、フレームは 27% 短くなり、flush ごとの時間は 24% 短くなった。
- 適用の中央値は 5% 短い。ただし、範囲が重なるので、差があるとは言えない。
- `codegen-units = 1` だけを足したビルドは、今のビルドと変わらなかった。フレームは 166.3 µs (165.2 から 170.8) だった。
- `lto = true` に `codegen-units = 1` を足しても、フレームは 118.3 µs (117.4 から 132.7) で、`lto = true` だけのときと範囲が重なった。

GUI が 1 フレームを描く時間は変わらなかった。

- GUI を `run_inactive` で起動し、nvim のタイマーから、同じ 4 つのキーを 10 ms ごとに 300 個送った。nvim には `--clean -n -i NONE` を付けた。`guifont` は `Menlo:h6` で、grid は 160 × 48 だった。表示は 60 Hz で、表示倍率は 2 である。
- 一時的な計測コードで、main が描く `flush` 1 つに使う時間を測った。フォントとタイトルの確認、`frame::build`、`present` を含む。
- 今のビルドと `lto = true` のビルドを交互に 8 回ずつ起動した。1 回の起動で、約 415 フレームを描いた。load average は 20 から 17 だった。
- 1 フレームの時間の中央値は、今のビルドが 7.96 ms (7.89 から 8.00)、`lto = true` が 7.93 ms (7.83 から 8.01) だった。差は、回ごとのばらつきより小さい。
- この時間を決めているのは、`nextDrawable` の待ちである。同じ手順で動く今のビルドの main を、`sample` で 2 秒調べた (1 回)。938 回の標本のうち、855 回が `App::flushed` の中にあった。そのうち 803 回は、`CAMetalLayer` の `nextDrawable` で待っていた。`frame::build` は 24 回だった。
- 200 × 60 の flush ごとの 216.8 µs は、7.96 ms の 2.7% である。`lto = true` で減る 51.3 µs は、0.6% である。
- 減るのは、main の CPU の時間である。キーを押してから画面が変わるまでの時間は、測れるほどは変わらないと見ている。
- 起動から最初のフレームの `present` が戻るまでの時間も、差が測れなかった。[D16](#d16-起動の速さ-r71-r72) と同じ形の計測コードで、交互に 15 回ずつ起動した。中央値は、今のビルドが 74.0 ms (69.2 から 96.4)、`lto = true` が 76.8 ms (70.7 から 95.8) だった。load average は 5.8 だった。

ビルドにかかる時間も測った。

- 何もない出力先への `cargo build --release -p neovim-gui` を、交互に 3 回ずつ測った。今のビルドは 5.6 s、5.6 s、5.6 s で、`lto = true` は 8.9 s、8.8 s、8.5 s だった。load average は 12.7 から 9.0 だった。依存する crate のソースは、手元にあった。
- 実行ファイルは、928000 バイトから 727872 バイトになった。
- `lto = true` のビルドで、`cargo test --release --workspace` が通った (1 回)。AppKit テストと login shell のテストを含む。

GUI は、release ビルドを `lto = true` で作る。

- 変更は、ルートの `Cargo.toml` の `[profile.release]` だけである。コードは変えない。
- debug ビルドとテストは変わらない。延びるのは、`tools/bundle.py` が動かす release ビルドである。
- `lto = "thin"` は選ばなかった。フレームが `lto = true` より 9.0 µs 長い。ビルドの時間は比べていない。
- `codegen-units = 1` は足さない。上の測定で、時間が変わらなかった。
- `Ui::cell` と `Ui::hl` に `#[inline]` を付ける方法も選ばなかった。crate をまたぐ呼び出しを足すたびに、付けるかどうかを決めることになる。この方法は測っていない。

## D49 大きな見出しは、nvim が空けたセルに GUI が描く

使う人は、Obsidian のように、markdown の見出しを大きく見ながら編集したい。見出しはレベルごとに違う大きさにし、同じバッファの中で編集する。terminal の中の nvim は、どの文字も 1 つか 2 つのセルに描くので、本文より大きな文字は GUI にしか描けない。

GUI は、配置を決めない。

- プラグインが、大きな文字に要るセルを、extmark で grid の中に空ける。空けるのは、見出しの文字の後ろに置く空白の inline の virt_text と、見出しの上に置く 1 行の virt_lines である。
- nvim は、空けたセルを含めて、カーソル、折り返し、スクロール、検索、Visual、補完のメニューを、今までどおり grid のセルで扱う。
- GUI は、印の付いたセルの上に、文字を大きく描くだけである。GUI は、markdown も、窓も、折り返しも、見出しのレベルも知らない。
- markdown に関することは、すべてプラグインが決める。プラグインは GUI とは別のリポジトリに置き、使う人が init.lua で有効にする。GUI は、プラグインを自分では読み込まない。

この形は、使い捨ての試作で決めた。

- 試作は 4 回作った。ブランチは `proto/md-heading-2x`、`proto/md-heading-2x-r2`、`proto/md-heading-2x-r3`、`proto/md-heading-2x-r4` で、main には入れない。
- 最後のプラグインは、`proto/md-heading-2x-r4` の `proto/md-heading/sync4.lua` である。
- 最後の GUI は、同じブランチの `crates/app/src/frame.rs`、`atlas.rs`、`preedit.rs` である。r3 から r4 の間で、この 3 つは変えていない。

D49 と D50 の測定は、この試作で行った。条件は次のとおりである。

- 2026-12-03 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 の、表示倍率 2 のディスプレイで測った。
- nvim は 0.12.7 で、`--clean -n -i NONE` で起動した。
- `guifont` は `PlemolJP Console NF Medium:h12:w7`、`linespace` は 2 である。セルの幅は 14 ピクセルになる。
- 断りがなければ、各 1 回である。

配置の式は、2 つの方法を目で見て比べて決めた。

- 最初の試作は、見出しの文字ごとに 2 × 2 のセルを空け、文字を 2 倍のセルに描いた。レベルごとに小さくした字形を同じ 2 倍のセルに描くと、字の間が空いて見えた。
- レベルの倍率に合わせて空けるセルを減らすと、字の間は空かなかった。試作は、この方法を levelfit と呼んだ。今の配置の式は、この方法である。

予約行は、見出しの上に置く。

- 予約行を見出しの下に置くと、補完のメニューが見出しの下半分を覆った。nvim は、メニューをカーソルの行のすぐ下に出す。予約行を上に置くと、メニューは見出しを覆わなかった。
- 予約行を上に置いたとき、メニューの左端は、どのレベルでも、描いたカーソルから 7 ピクセル以内にあった。半セル分である。
- nvim 0.12.7 は、`topfill` が 0 なら、topline の行の virt_lines_above を描かない。見出しが topline にあると、予約行が見えない。
- プラグインは、`topfill` を 1 にして、予約行を見せられる。それでも、使う人が `<C-e>` で予約行だけを上に送れば、予約行は見えない。そのため、GUI は、予約行のない並びも描く (R9.3)。
- 予約行のない並びは、下の行を借りない。折り返した見出しでは、下の行が次のセグメントの予約行だからである。GUI は、借りる代わりに、文字の行の中だけを描く。

後に、予約行は文字の行の下に置くことにした ([D71](#d71-予約行は文字の行の下に置く))。

nvim の幅の API は、conceal を数えない。試作の headless の nvim で確かめた。

- 170 vcol の見出しで、`virtcol`、`strdisplaywidth`、`nvim_win_text_height` は、`conceallevel` が 0 でも 2 でも同じ値を返した。行数は 3 だった。
- nvim は、隠していない vcol で折り返す。隠した文字も、行の幅を使う。そのため、隠した文字の多い行は、右に空きが残る。
- 配置の式の W は、GUI が grid で受け取ったセルの表示幅で数える。隠した文字は grid に来ないので、W に入らない。
- そのため、プラグインは、W を nvim の幅の API から得られない。どの文字が見えているかは、プラグインが自分で知る必要がある。

次の規則は、試作になかった。本番で作るときに、目で見て確かめる。

- 並びの文字の下線、波線、取り消し線、上線。試作は、並びの文字の線を描かなかった。
- カーソルが並びの上にあるときの `firstRectForCharacterRange` の矩形。試作は、この矩形を表示しただけで、計算は変えていない。

## D50 倍率の印は、ext_hlstate で届くグループの名前で伝える

試作は、セルを大きく描くことを `altfont` で伝え、倍率 g を `blend` で伝えた。g は `1 + blend / 100` だった。本番では、この形を使わない。

- `blend` は、nvim と GUI にとって意味のある属性である。GUI は、カーソルの hl の `blend` が 100 なら、カーソルを描かない (R4.12)。同じ属性を、セルでは大きさとして、カーソルでは透明さとして読むことになる。
- `altfont` と `blend` は、使う人の colorscheme も付けられる。付けたセルを、GUI は大きく描いてしまう。

GUI は `ext_hlstate` で attach し、グループの名前を印として読む。

- nvim は、`hl_attr_define` の `info` に、その hl を作ったハイライトを並べて送る。各要素の `hi_name` が、グループの名前である。
- 印の名前は、`NeovimGuiScale` の後に 3 桁の数を付けたものである。数は g の 100 倍で、`NeovimGuiScale175` は g = 1.75 を表す。
- 文字の後ろに空けたセルと予約行のセルは、`NeovimGuiScalePad` で表す。見出しの中の空白と、空けたセルを区別するためである。
- 名前は GUI の名前で始まるので、colorscheme のグループと偶然には重ならない。
- GUI の規則は、見出しを知らない。印を付けたのが見出しでなくても、同じ規則で描く。

グループの名前が `info` に残る条件を、プローブで確かめた。

- 2026-12-03 に、nvim 0.12.7 を `--embed --clean -n -i NONE` で起動し、`{ext_linegrid = true, ext_hlstate = true, rgb = true}` で attach した。
- 1 行の 5 列に、extmark の `hl_group` で印を付けた。2 列目には、`NeovimGuiScalePad` の空白を inline の virt_text で置いた。
- 1 回である。プローブのスクリプトは一時的なもので、コミットしていない。

| 試したこと | セルの `info` にあった名前 |
|---|---|
| `{bold = true}` のグループ | そのグループ |
| `{altfont = true}` のグループ | そのグループ |
| `{link = "Title"}` のグループ | `Title` |
| `{}` のグループ | なし。セルの hl は 0 になった |
| 同じ `{bold = true}` を、2 つの名前で定義 | それぞれの名前。hl の id も別になった |
| `matchaddpos` で bold の hl を重ねる | 両方の名前 |
| Visual で選ぶ | グループと `Visual` |
| `/` で検索する | グループと `CurSearch` |
| `cursorline` を入れる | `CursorLine` とグループ |

- link のグループは、リンク先の名前になる。空のグループは、セルに残らない。そのため、印のグループは、`link` を使わず、自分の属性を 1 つ以上持つ。
- 試作のプラグインは、印のグループに `bold` を付けた。見出しは太字になる。空けたセルは空白なので、bold でも何も描かれない。
- inline の virt_text の空白は、Visual と検索の色を受けなかった。`cursorline` の色は受けた。virt_lines の行は、`cursorline` の色を受けなかった。
- そのため、GUI は、大きな文字の背景色で、文字の区間の 2 行全体を塗る。空けたセルの背景色は使わない。Visual と検索の色は、文字の間で途切れない。

`ext_hlstate` を使うと、nvim は `hl_attr_define` ごとに `info` を送る。通知が長くなる分は、測っていない。

上流では、文字の大きさを highlight の属性で伝える話がある。2026-12-03 に、次の 2 つのページを読んで確かめた。

- [issue #32539](https://github.com/neovim/neovim/issues/32539) は、statusline などの文字の大きさを変えたいという要望である。開いている。
- [PR #40197](https://github.com/neovim/neovim/pull/40197) は、kitty の文字の大きさの指定を TUI で試す draft である。highlight の属性に、仮の書き方で大きさを入れる。開いている。
- 2026-07-11 に、justinmk は、PR #40197 で、仮の書き方の代わりに `fontsize` のような新しい属性を勧めた。どの論理行も、grid の行の高さの整数倍にすることも勧めた。
- 2026-07-12 に、justinmk は、highlight の属性で足りなければ、UI のイベント (`:help ui-events`) を広げる必要があると書いた。

nvim に大きさの属性が入れば、この名前の規約はその属性に置き換える。GUI が名前を読むのは `crates/core` の `Ui::handle` だけなので、GUI の置き換えは `crates/core` の中で済む。プラグインは、グループの名前の代わりに、その属性を付ける。

## D51 プラグインは、約束を client info の属性で確かめる

印を付けるプラグインは、GUI とは別のリポジトリに置く ([D49](#d49-大きな見出しはnvim-が空けたセルに-gui-が描く))。プラグインは、印を読む UI が attach しているかを確かめる必要がある。印を読まない UI では、空きセルと予約行が、ただの空白として見える。

最初の案では、プラグインは client の名前を見た。`nvim_list_uis()` の UI のうち、client の名前が `neovim-gui` のものがあれば、印を付けた。この案は採らない。

- 名前は GUI を指し、約束を指さない。同じ約束に従うほかの GUI では、プラグインが動かない。
- 約束を変えたとき、プラグインは、GUI がどの版に従うかを知れない。

GUI は、`nvim_set_client_info` の `attributes` に、約束の名前と版を入れる。

- キーは `neovim_gui_scale` で、値は版の `"1"` である。
- キーは、印のグループの名前 `NeovimGuiScale` と同じ語からなる。キーは約束を指すので、ほかの GUI も同じキーを入れられる。
- `attributes` は、文字列から文字列への map である。そのため、版も文字列で送る。
- GUI は、最初の要求で `SetClientInfo` をすでに送っている。キーを 1 つ足すだけで、要求は増えない。
- client の名前 `neovim-gui` は変えない。
- [D50](#d50-倍率の印はext_hlstate-で届くグループの名前で伝える) のとおり、nvim に大きさの属性が入れば、印の伝え方が変わる。そのときは版を上げる。

プラグインが属性を読めることを、プローブで確かめた。

- 2026-12-03 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で、nvim 0.12.7 を `--embed --clean -n -i NONE` で起動した。
- GUI と同じく、`attributes` が `{neovim_gui_scale = "1"}` の `nvim_set_client_info` を送ってから、`nvim_ui_attach` を送った。
- `--cmd` の Lua と、起動の後の `nvim_exec_lua` で、`nvim_list_uis()` の各 UI の `chan` を `nvim_get_chan_info` に渡した。
- どちらでも、UI は 1 つで、`client.name` は `neovim-gui`、`client.attributes` は `{neovim_gui_scale = "1"}` だった。
- 4 回動かし、4 回とも同じだった。
- [spec.md の約束を知らせる](spec.md#約束を知らせる-r910) の Lua の関数は、属性があれば 1 を、なければ nil を返した。各 1 回である。
- `--cmd` は init.lua より前に動くので、init.lua でも属性を読める。
- プローブのスクリプトは一時的なもので、コミットしていない。

次の案は採らなかった。

- GUI が `nvim_exec_lua` で `vim.g` の変数を設定する。要求が 1 つ増える。UI が 2 つ attach したとき、どちらの UI が印を読むのかがわからない。

## D52 本文より小さい文字は、その文字のセルの中に小さく描く

参照のプラグインは、見出しの大きさを GitHub の markdown の CSS に合わせる。h5 は 0.875 倍、h6 は 0.85 倍で、本文より小さい。2026-12-03 に、[github-markdown-css](https://github.com/sindresorhus/github-markdown-css) で確かめた。

grid の中で、プラグインはセルを減らせない。どの文字も、1 つか 2 つのセルを使う。そのため、倍率 g が 1 より小さい印は、拡大と別の規則にする。

- プラグインは、空きセルも予約行も置かない。
- GUI は、各文字を倍率 g で、その文字のセルの中央に描く。全角文字では、2 セルの中央である。
- 文字は、自分のセルから動かない。そのため、カーソル、Visual、検索の色のセルは、文字と同じ位置にある。
- 代わりに、字の間が広がる。文字の送り幅は、セルの幅の g 倍である。字の間は、セルの幅の 1 − g 倍だけ広がる。g が 0.88 なら 0.12 倍、0.85 なら 0.15 倍である。
- 広がった字の間がどう見えるかは、測っていない。本番で作るときに、画面で見て決める。

次の案は採らなかった。

- 拡大の並びと同じく、文字を詰めて描く。k 番目の文字を、並びの左端から g × W_{k−1} セルの位置に描く。文字は、自分のセルから左にずれる。ずれは行の右ほど大きくなり、(1 − g) × W セルになる。カーソルと Visual の色のセルは、文字と重ならなくなる。

倍率の範囲は、0.5 から 2 にする。

- 上限の 2 は、拡大の文字を、予約行と文字の行の 2 行に描くことから決まる。
- 下限の 0.5 は、描き方からは決まらない。0.5 より小さい文字を使う場面が見つかるまで、範囲を広げない。
- 倍率が 1 の文字には、印を付けない。印のないセルと同じに描くからである。
- 名前の数は 3 桁なので、倍率は 0.01 刻みである。h5 の 0.875 のように、刻みに乗らない倍率は、プラグインが丸める。

この規則は、試作になかった。字の間に加えて、次の 2 つも、本番で作るときに目で見て確かめる。

- 縮小の文字の線は、1 倍のセルと同じ位置と太さで引く。文字の baseline は、1 倍の baseline より `(1 − g) × (b − cell_height / 2)` ピクセル上にある。下線は、その分だけ文字から離れる。b は、1 倍の行の上端から baseline までのピクセル数である。
- `Block` のカーソルの中の文字を、g 倍で描き直すこと。

## D53 1 つのセルの文字は、CoreText の CTLine で並べて描く

GitHub issue #99 で、1 つのセルの中でも shaping をしないために、次の 3 つが起きると報告があった。

- フォントにない文字を含むセルでは、セルの文字列の全体に 1 つのフォントを選んでいた。`a` と U+20DD のセルでは、CoreText が Monaco を返した。Monaco には U+20DD がないので、記号は消えた。
- 合成した文字がない並びは、字形を送り幅の順に並べていた。「か」と U+309A のセルでは、送り幅が 2 倍になり、「か」が左にずれた。
- 絵文字の列は、部品の字形が並んでいた。国旗、ZWJ の家族、肌の色の付いた U+1F44D、keycap の 1 は、nvim 0.12.7 がどれも 1 つのセルに入れて送る。

GUI は、セルの文字を CTLine で 1 行に並べ、`CTLineDraw` で描く ([spec.md の書体と装飾](spec.md#書体と装飾-r44-r54))。

- 属性は、書体のフォントと、true にした `kCTForegroundColorFromContextAttributeName` である。代わりのフォントは、CTLine が run ごとに選ぶ。`CTFontCreateForString` は呼ばない。
- `kCTForegroundColorFromContextAttributeName` があると、`CTLineDraw` は context の塗りの色で描く。属性の前景色は使わない。
- 今までと同じ CGContext に描くので、白で描く規則と、合成する bold と italic の規則は変わらない。
- CGContext は形ごとに作って捨てる。`CTLineDraw` が context に残す状態は、ほかの形に届かない。
- 形の範囲は、`CTLineGetImageBounds` が返す行のインクの範囲から求める。
- セルの送り幅は、`CTLineGetTypographicBounds` が返す行の幅である。
- 字形 0 を捨てる処理は消した。この処理は、`CTFontGetGlyphsForCharacters` が surrogate pair の後半に置く字形 0 のためのものだった。CTLine では、variation selector だけのセルは、インクのない字形 65535 になる。
- 色付きかどうかは、行の各 run の属性にあるフォントで決める。どの run のフォントも `kCTFontTraitColorGlyphs` を持つときだけ、色付きの文字として描く。色付きとして描くと、色付きでない字形は、どの背景にも白で描かれる。前景色で塗ると、絵文字は前景色の形として見える。
- 試した国旗、ZWJ の家族、肌の色、keycap は、どれも Apple Color Emoji の 1 つの run の、1 つの字形だった。形は 😀 と同じ大きさで、送り幅も同じだった。

次の方法は選ばなかった。

- run ごとに字形と位置を写し、`CTFontDrawGlyphs` で描く。形の範囲は、字形ごとの `CTFontGetBoundingRectsForGlyphs` を位置にずらして合わせる。下の比較で、形はほぼ同じで、コードは長かった。
- 1 文字のセルだけ、今までの方法で描く。下の測定で、増える時間は 1 ms より短かったからである。1 ms を超えたら戻す、と測る前に決めた。1 ms は、#97 で測った最初のフレームまでの 70.7 ms の約 1.4% である。

`CTLineDraw` と `CTFontDrawGlyphs` の `Font::rasterize` を、640 通りで比べた。

- フォントは、Menlo、Monaco、Hiragino Sans、Courier New の 12 pt である。
- セルの文字は、`a`、`g`、`|`、`W`、「あ」、「鬱」、😀、国旗、ZWJ の家族、肌の色、keycap、`a` と U+20DD、「か」と U+309A、「か」と U+3099、`e` と U+0301、U+FA19、空白、U+FE00、`│`、`─` の 20 通りである。
- 書体は、標準、bold、italic、bold で italic の 4 通りで、表示倍率は 1 と 2 である。
- 2026-12-04 に、Apple M2 Pro、macOS 27.0.1 で、各 1 回比べた。nvim は使っていない。
- 634 通りは、形の幅と高さ、ずれ、送り幅、色付きかどうか、全画素が一致した。
- 違ったのは、合成した italic の `a` と U+20DD の 6 通りである。Monaco の italic と bold で italic の倍率 1 と 2、Hiragino Sans の italic と bold で italic の倍率 1 だった。Menlo と Courier New は italic の書体を持つので、italic を合成しない。
- 6 通りとも、形の大きさ、ずれ、送り幅は一致した。違ったのは画素だけである。

違いの元は、U+20DD の字形の位置だった。

- このセルでは、`a` と U+20DD が、Lucida Grande または Hiragino Sans の 1 つの run になる。U+20DD の字形は、baseline から 1.2 pt ほど下に置かれる。Monaco では 1.26 pt 下である。
- `CTFontDrawGlyphs` は、各字形を、その位置を原点として傾ける。字形の位置は動かない。
- `CTLineDraw` の画素は、位置の x から 0.2 y を引いて `CTFontDrawGlyphs` に渡した画素と一致した。Monaco と Hiragino Sans、italic と bold で italic、倍率 1 と 2 の 8 通りで、全画素が一致した。
- `CTLineDraw` は、baseline の下に置いた字形を右に動かす。Monaco の U+20DD では、0.25 pt 右である。
- spec.md の合成する italic の規則では、高さ y の点は右に 0.2 y ずれる。baseline の下の点は左にずれる。この規則に比べると、Monaco の U+20DD は、`CTFontDrawGlyphs` で 0.25 pt、`CTLineDraw` で 0.5 pt 右にある。
- 8 通りとも、インクは形の中に収まった。形の左端と右端の 1 列には、インクがなかった。

コードの量も比べた。

- `font.rs` の `#[cfg(test)]` より前の行から、空行とコメントの行を除いて数えた。
- 変更の前は 391 行で、`unsafe` を含む行は 15 行だった。
- `CTFontDrawGlyphs` で描く方法は 430 行で、`unsafe` を含む行は 20 行だった。
- `CTLineDraw` で描く方法は 381 行で、`unsafe` を含む行は 18 行だった。

`CTLineDraw` は、`CTFontDrawGlyphs` より、1 回の中央値で 0.17 から 0.59 µs 遅かった。

- 条件は、下の `Font::rasterize` の 1 回の時間と同じである。2 つの方法を交互に 9 回ずつ測った。1 分間の load average は、開始時が 2.79、終了時が 2.59 だった。
- 表の値は 9 回の中央値で、括弧の中は 9 回の範囲である。

| セルの文字 | `CTFontDrawGlyphs` | `CTLineDraw` |
|---|---|---|
| `a` | 4.20 µs (4.10 から 4.46) | 4.39 µs (4.25 から 4.61) |
| 鬱 | 7.68 µs (7.49 から 7.94) | 7.85 µs (7.72 から 8.46) |
| か、U+309A | 10.31 µs (10.22 から 10.39) | 10.51 µs (10.27 から 11.03) |
| 国旗 | 11.90 µs (11.72 から 12.49) | 12.49 µs (12.10 から 13.02) |

- 最初の画面で増える時間を、下と同じ掛け算で求めた。94 × 0.19 µs と 112 × 0.17 µs で、合わせて 0.04 ms である。
- この差より、コードが短く、`unsafe` が少ないことを選んだ。

NFC の正規化は残した。

- 正規化をやめると、`font.rs` のテストで、U+1112 U+1161 U+11AB のセルが「한」のセルと一致しなかった。「か」と U+3099、`e` と U+0301 は一致した。
- 一致しなかったのは、送り幅だけである。字形、位置、形の大きさ、全画素は一致した。Menlo 12 pt で、行の幅は 10.379999999999997 pt と 10.38 pt だった。Hiragino Sans 12 pt の `e` と U+0301 も、7.056000000000001 pt と 7.056 pt だった。
- 形は、送り幅の中央をセルの横幅の中央に合わせ、ピクセルに丸めて置く。丸める前の値がちょうど 0.5 なら、最後の桁の違いで 1 ピクセルずれる。
- 正規化は 1 回 0.47 µs である ([D47](#d47-複数の文字からなるセルは-nfc-に正規化して描く))。分けた文字のセルを、合成した文字のセルと送り幅まで一致させるために残す。

`Font::rasterize` の時間を測った。条件は次のとおりである。

- 2026-12-04 に、Apple M2 Pro、macOS 27.0.1、rustc 1.95.0 で、release ビルドの `Font::rasterize` を測った。nvim は使っていない。
- フォントは Menlo 24 pt で、表示倍率は 2 である。
- 1 回の測定では、同じ文字を 1000 回描いてから、10000 回の平均を測った。
- 変更の前と後を、交互に 9 回ずつ測った。1 分間の load average は、開始時が 2.87、終了時が 3.04 だった。
- 表の値は 9 回の中央値で、括弧の中は 9 回の範囲である。
- 計測のコードは一時的なもので、コミットしていない。

| セルの文字 | 前 | 後 |
|---|---|---|
| `a` | 2.43 µs (2.36 から 2.50) | 4.29 µs (4.26 から 4.35) |
| 鬱 | 3.75 µs (3.70 から 3.89) | 7.81 µs (7.71 から 7.93) |
| か、U+309A | 4.56 µs (4.48 から 4.65) | 10.42 µs (10.36 から 10.53) |
| 国旗 | 5.95 µs (5.87 から 6.10) | 12.26 µs (12.15 から 12.33) |

- 同じ文字を続けて描くので、CoreText のキャッシュが効いた時間である。
- 最初の画面で増える時間を、掛け算で求めた。ASCII の 94 字で 94 × 1.86 µs = 0.17 ms、D46 の前の画面を描いた日本語の 112 回で 112 × 4.06 µs = 0.45 ms である。合わせて 0.63 ms である。
- #97 の測定では、最初のフレームの `present` が戻るまでが 70.7 ms だった。0.63 ms は、その約 0.9% である。1 ms より短い。
- 起動から最初のフレームまでの時間は測らなかった。#97 の 12 回の範囲は 68.6 から 74.0 ms で、増える時間より大きいからである。

新しいプロセスで、最初の画面に当たる処理も測った。

- 条件は上と同じである。プロセスごとに 1 回、`Font::load` の後、`Font::metrics`、ASCII の 94 字、日本語の 112 字の `Font::rasterize` の順に測った。
- 日本語の 112 字は、この文書の D46 から、全角の文字を重ならないように先頭から取った。
- 表の値は 9 回の中央値で、括弧の中は 9 回の範囲である。

| 処理 | 前 | 後 |
|---|---|---|
| `Font::metrics` | 0.0055 ms (0.0048 から 0.0080) | 0.47 ms (0.43 から 0.51) |
| ASCII の 94 字 | 2.72 ms (2.30 から 3.20) | 3.01 ms (2.95 から 3.06) |
| 日本語の 112 字 | 16.80 ms (16.18 から 18.05) | 7.33 ms (7.24 から 7.48) |
| うち日本語の最初の 1 字 | 12.04 ms (11.60 から 13.51) | 1.52 ms (1.48 から 1.53) |

- 後の `Font::metrics` は、プロセスで最初の CTLine を作る。`│` の幅を CTLine で求めるからである。
- 前の日本語の最初の 1 字は、プロセスで最初の `CTFontCreateForString` を呼ぶ。
- 2 字目から後の 1 字の中央値は、ASCII で 24.4 µs から 27.5 µs に、日本語で 42.0 µs から 50.0 µs に増えた。
- ASCII だけの最初の画面では、後のほうが約 0.8 ms 遅い。日本語を含む最初の画面では、後のほうが速い。

ウィンドウの画像でも確かめた。条件は次のとおりである。

- GUI は `run_inactive` で起動し、自分のウィンドウを `CGWindowListCreateImage` で撮った。表示倍率は 2 である。
- nvim 0.12.7 を `--clean -n -i NONE` で起動し、`guifont` を `Menlo:h24` にした。
- 行に、国旗、ZWJ の家族、肌の色の付いた U+1F44D、keycap の 1、`a` と U+20DD、「か」と U+309A、「か」、😀 を 1 つずつ入れた。
- 変更の前と後で 1 回ずつ撮った。

結果は次のとおりである。

- 前は、国旗は四角で囲んだ J と P、家族は 3 人、肌の色は U+1F44D と色の見本、keycap は `1` と空の四角で描かれた。`a` と U+20DD は、円のない Monaco の `a` だった。
- 後は、4 つの絵文字の列は、どれも 1 つの絵文字で描かれた。`a` と U+20DD は、円で囲んだ Lucida Grande の `a` だった。円はセルの外にはみ出す。はみ出した形は切り取らない ([spec.md のセルの位置](spec.md#セルの位置))。
- 「か」と U+309A の行の「か」は、「か」だけの行より、前は 24 ピクセル左に、後は 1 ピクセル左にあった。2 つの行の、列ごとのインクの量が最もよく重なるずれを求めた。
- D47 と同じく、濁点、半濁点、アクセントを分けた「がぎぐぱデータé」の行と、合成した同じ文字の行も比べた。列 5 から grid の右端まで、違う画素は前も後も 0 だった。
- 後の 2 つの画像は、`CTFontDrawGlyphs` で描いた版の画像と、全画素が一致した。

### nvim 0.13 で 2 セルに戻った並び

nvim 0.13.0 は、一部の文字の並びを、0.11 より前と同じく 2 セルで送る。news.txt は、タイ語の音節 `สำ` と、濁点の付いた半角カナ `ｶﾞ` を例に挙げる。2 セルの並びは、全角文字と同じく、右半分のセルを空文字列にして届く。GUI は、ほかの全角文字と同じく、2 セル分の横幅の中央に描く ([spec.md のセルの位置](spec.md#セルの位置))。コードは変えない。

2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で確かめた。nvim は、Homebrew の 0.13.0 と、公式の release の 0.12.7 (macOS arm64) である。nvim は `golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、40x8 で attach した。行に並びと `a` を入れ、`grid_line` のセルを見た。各 1 回である。

| 並び | 0.12.7 | 0.13.0 |
|---|---|---|
| `สำ`、`กำ` | 1 セル | 2 セル |
| `ｶﾞ`、`ﾊﾟ`、`ｳﾞ` | 1 セル | 2 セル |
| `กิ`、`e` と U+0301、`a` と U+20DD、keycap の 1 | 1 セル | 1 セル |
| 「か」と U+3099、「か」と U+309A、国旗、ZWJ の家族、肌の色の付いた U+1F44D | 2 セル | 2 セル |

- 0.13.0 で 2 セルになった並びも、文字列は 1 つのセルに入って届いた。`สำ` は U+0E2A と U+0E33、`ｶﾞ` は U+FF76 と U+FF9E である。
- U+0E33 と U+FF9E は結合文字でないので、NFC の正規化では変わらない ([D47](#d47-複数の文字からなるセルは-nfc-に正規化して描く))。

ウィンドウの画像でも確かめた。条件は次のとおりである。

- GUI は `run_inactive` で起動し、自分のウィンドウを `CGWindowListCreateImage` で撮った。表示倍率は 2 である。
- nvim は `--clean -n -i NONE` で起動し、`guifont` を `Menlo:h24` にした。セルは 29 × 56 ピクセルである。
- `สำa`、`ｶﾞa`、`かa`、`aa`、`xสำx`、`xｶﾞx` の 6 行を入れた。カーソルは最後の行の最後の `x` に置いた。各版で 1 回撮った。
- 表は、行の中で背景と違う画素がある列の範囲である。列 0 の左端から、セルの幅を単位に数えた。

| 行 | 0.12.7 | 0.13.0 |
|---|---|---|
| `xสำx` | 0.03–1.45、1.59–2.97 | 0.03–0.97、1.14–1.93、2.07–2.79、3.03–3.97 |
| `xｶﾞx` | 0.03–1.41、1.48–1.83、2.00–3.00 | 0.03–0.97、1.21–1.93、2.00–2.34、3.00–4.00 |

- 0.12.7 では、`สำ` と `ｶﾞ` は 1 セルの横幅の中央に置かれ、左右の `x` に重なった。`x` と並びの形が、1 つの範囲につながった。
- 0.13.0 では、並びの形は列 1 と列 2 の中に収まり、`x` と重ならなかった。
- 行の先頭の `สำ` と `ｶﾞ` は、0.12.7 では列 0 の左の余白に 0.31 セルはみ出した。0.13.0 では、列 0 の中から始まった。
- `xｶﾞx` の最後の範囲は、最後の `x` の上のカーソルである。

## D54 メッセージは、届いたバイト列の上で読む

GitHub issue #108 で、nvim が redraw を速く送り続けると、GUI のメモリが約 2 GB まで増えると報告があった。

`rpc::Decoder` は、メッセージを `Value` の木にしていた。main は、手元のバイト列をすべて木にしてから扱う。木は、元のバイト列よりずっと大きい。`grid_line` の 1 つのセル `["a", 5]` は、msgpack では 4 バイトである。木では、セルごとに `Vec` と `String` を 1 つずつ heap に確保する。`Value` は 1 つで 32 バイトある。

そこで、木を作らずに、届いたバイト列の上で値を読む形を試した。`ValueRef` は、バイト列の中の 1 つの値を指す。配列の要素は、読むときに 1 つずつ取り出す。`Ui` は、木と同じ形で値を読める。たとえば、`grid_line` の引数は、`[_, row, col, cells]` の形で取り出す。

### 試作で比べた

2026-12-05 に、木 (A) と `ValueRef` (B) を 1 つのバイナリに入れて比べた。Apple M2 Pro、メモリ 16 GB、macOS 27.0.1、rustc 1.95.0、release ビルドである。同じマシンで別のベンチマークが動いていて、load average は 1.2 から 3.6 だった。A と B は交互に走らせた。

入力は、nvim v0.12.7 の出力を記録したバイト列である。nvim は `--embed --clean -n -i NONE` で起動し、GUI と同じ要求で 80x24 の UI として attach した。負荷は issue #108 のもので、Lua のループで画面全体の行を書き換えて `redraw` を呼ぶ。記録は 134,219,187 バイトで、93,113 個のメッセージと 28,173 回の `flush` を含む。記録の間、nvim は約 52 MB/s で書いた。

記録の先頭の 64 MiB を、GUI と同じく 64 KiB ずつ渡して扱う時間を測った。各 10 回の中央値と範囲である。

| 読み方 | 扱う速さ | 67 MB を扱う間の heap の確保 |
|---|---|---|
| 値の終わりを探すだけ | 819 MB/s (805–839) | 8 回 |
| A | 61.6 MB/s (60.3–62.5) | 約 3,980 万回 |
| B | 189.6 MB/s (185.6–191.5) | 約 4,800 回 |

記録の中の 33.6 MB を 1 回で扱うときの、確保中の heap の最大も測った。確保を数える allocator で測り、各 3 回とも同じ値だった。

| 読み方 | 確保中の最大 | バイト列に対する比 |
|---|---|---|
| A | 808.3 MB | 24.1 倍 |
| B | 67.2 MB | 2.0 倍 |

B の 2 倍は、届いたバイト列と、それを写した `Decoder` のバイト列である。

A と B で、28,173 回の `flush` のそれぞれの後に `Ui` を比べた。すべてのセルの文字と hl、カーソル、モード、hl の表が一致した。

GUI でも、issue #108 の負荷を 25 秒ずつ動かした。GUI は `run_inactive` で起動し、前面に出さなかった。遅れは、バイト列が届いてから、そのバイト列を含むフレームを描くまでの時間である。main の使用時間は、nvim が約 50 MB/s で書いた秒の、1 秒あたりの値である。

| 読み方 | 回数 | load average | 最大 RSS | 最大の遅れ | main の使用時間 |
|---|---|---|---|---|---|
| A | 9 | 2.02–3.57 | 106–334 MB | 14–266 ms | 0.86–0.99 秒 |
| B | 13 | 2.52–3.39 | 55–58 MB | 17–25 ms | 0.30–0.39 秒 |

A のどの回も、issue の 2 GB までは増えなかった。issue では、load average が 2.2 以下の回で増えた。メモリの判断は、上の確保中の最大で行った。

### 分かったこと

- B で配列の k 番目の要素を取り出すと、その前の要素をすべて読み飛ばす。最初の試作は、`grid_line` の引数を 8 つまで集めていた。そのため、5 番目の引数を探して、セルの配列を読み飛ばしていた。4 つだけ集めると、約 20% 速くなった。前後で各 5 回測った。そこで、イベントごとに、読む引数の数を決める。
- B の時間の 35% は値の読み飛ばし、21% は値の終わりを探す scan、19% は header の読み取りだった。B は、1 つのセルのバイト列を約 3 回読む。
- 木の形をやめて、バイト列を前から 1 回だけ読めば、約 260 MB/s になると見積もった。これは推測である。`Ui` が木の形で読めなくなるので、選ばなかった。
- B は、記録の間に nvim が書いた約 52 MB/s の、約 3.6 倍の速さで扱う。

### 実装の後

2026-12-05 に、実装したコードを測った。マシン、macOS、rustc、release ビルド、記録は、上の試作と同じである。測るためのコードは、一時的に書いた example で、コミットしていない。扱う速さは、上と同じく、記録の先頭の 64 MiB を 64 KiB ずつ渡して測った。同じマシンで、ほかの作業のテストも動いていた。

実装の最初の形は、85.9 MB/s (85.7–86.3) で扱った。5 回の中央値と範囲である。profile では、時間の 37% が、inline されていない `extent` にあった。`extent` は、値の header の長さと要素の数を返す関数で、値の終わりを探す scan と、値の読み飛ばしが使う。

そこで、速くする変更をすべて入れてから、1 つずつ外して測った。外すと遅くなる変更だけを残した。すべて入れた形は、179.2 MB/s (173.7–180.0) で扱った。下の表は、外したときの速さである。どれも、各 6 回を交互に走らせた中央値と範囲である。変更を選ぶための測定の load average は、1.2 から 1.7 だった。

| 外した変更 | 外したときの速さ |
|---|---|
| `extent` の `#[inline(always)]` | 103.8 MB/s (102.8–104.4) |
| `Items::next` の `#[inline]` | 140.8 MB/s (138.3–141.6) |
| scan の位置と残りの数を、局所変数に置く | 158.0 MB/s (156.2–158.5) |
| 1 バイトの ASCII の文字列を、表で読む | 165.8 MB/s (162.1–166.6) |
| `ValueRef::head` の `#[inline(always)]` | 166.9 MB/s (166.0–167.5) |
| `skip` の `#[inline(always)]` | 168.0 MB/s (164.3–169.4) |
| header が 1 バイトの値を、`Head` を作らずに読む | 179.5 MB/s (179.1–180.4) |

- 最後の変更は、試作にあった。外しても遅くならなかったので、入れなかった。
- 値を読む関数にも `#[inline]` を試した。5 つすべてに付けた形は、183.1 MB/s (182.7–184.9) で扱った。`as_int` から外すと 175.8 MB/s (169.0–176.6)、`items` から外すと 180.2 MB/s (175.6–181.4) になった。`as_bool`、`as_str`、`entries` から外しても、範囲は重なった。そこで、`as_int` と `items` にだけ付けた。各 6 回である。
- ASCII の表は、128 文字の文字列から 1 文字を切り出す形より速かった。表は 191.9 MB/s (186.5–192.9)、切り出す形は 181.0 MB/s (177.9–182.0) だった。各 8 回である。
- 文字列を先に `str::from_utf8` で読む形は、かえって遅かった。110.4 MB/s (108.6–110.7) で、それを足す前は 114.6 MB/s (113.2–115.0) だった。各 5 回である。

残した変更を入れた実装を、A と試作の B と比べた。A は、試作の測り方の A をそのまま使った。A は main と同じコードである。A、実装、試作の B を 1 回ずつ順に走らせ、これを 12 回繰り返した。load average は 1.8 から 2.7 だった。どの回も、48,744 個のメッセージと 13,365 回の `flush` を扱った。

| 読み方 | 扱う速さ |
|---|---|
| A | 61.7 MB/s (60.6–62.4) |
| 実装 | 189.7 MB/s (186.1–193.6) |
| 試作の B | 188.1 MB/s (185.2–191.4) |

実装の時間を、上とは別の 1 回で profile した。5 秒の sample で、約 3,800 個を数えた。34% は、セルを grid に入れる部分を含む `Ui::handle` だった。22% は値の終わりを探す scan、22% は `Items::next` の読み飛ばし、13% は文字列の読み取りだった。1 か所が時間の大半を占めてはいない。

33.6 MB の take を 1 回で扱うときの、確保中の heap の最大も、上と同じく測った。A は、main のコードを同じ測り方で動かした。take は、`on_output` と同じく、すべてのメッセージを扱い終えるまで持った。各 3 回とも同じ値だった。

| 読み方 | 確保中の最大 | バイト列に対する比 |
|---|---|---|
| A | 808.3 MB | 24.1 倍 |
| 実装 | 67.2 MB | 2.0 倍 |

試作の測り方は、最後の版で、take を渡した直後に捨てるように変わった。その測り方では、A の最大は take の分だけ少ない 774.7 MB になる。実装の最大は、どちらの測り方でも 67.2 MB である。

記録の全体を 64 KiB ずつ渡し、28,173 回の `flush` のそれぞれの後に、`Ui` の状態の hash を出した。hash は、すべてのセルの文字と hl の番号、カーソル、モード、hl の表などから作る。hash は、`Ui` に一時的な関数を足したコピーで出した。main と実装の hash は、すべての `flush` で一致した。表を壊して `5` を `6` と読ませると、22,936 回の `flush` で一致しなくなった。

GUI でも、issue #108 の負荷を 25 秒ずつ動かした。GUI は、一時的な example から `run_inactive` で起動し、前面に出さなかった。nvim は、login shell の PATH にある v0.12.7 で、`--clean -n -i NONE` を付けた。main と実装を交互に 4 回ずつ動かした。RSS は、0.2 秒ごとに `proc_pid_rusage` で読んだ。load average は、各回の始めと終わりの 1 分の値である。GUI の CPU 時間は、GUI のプロセスが 1 回の間に使った時間の合計である。どの回も、nvim は 25 秒で自分で終了した。

| 読み方 | 回数 | load average | 最大 RSS | GUI の CPU 時間 | nvim のループ |
|---|---|---|---|---|---|
| A | 4 | 3.00–3.87 | 99–130 MB | 26.8–27.1 秒 | 1 秒あたり 10,513–10,605 回 |
| 実装 | 4 | 3.00–3.86 | 56–58 MB | 7.3–11.8 秒 | 1 秒あたり 10,424–11,398 回 |

A のどの回も、issue の 2 GB までは増えなかった。メモリの判断は、上の確保中の最大で行う。

- 実装は、試作の B と同じ速さで扱う。A の約 3.1 倍である。
- 実装は、記録の間に nvim が書いた約 52 MB/s の、約 3.6 倍の速さで扱う。
- この後、`Ui::apply` で、イベントごとに読む引数の数を、表でなく各イベントの分岐に書くように変えた。速さは変わらなかった。前は 190.2 MB/s (187.3–191.8)、後は 190.6 MB/s (189.2–194.8) で、交互に各 8 回走らせた。load average は 1.6 から 1.7 だった。`Ui` の hash も、すべての `flush` で main と一致した。

## D55 画像は、nvim が空けたセルに GUI が描く

GitHub issue #125 で、GUI で画像を見たいと要望があった。画像のファイルを 1 つだけ開く場合と、markdown の中の画像の、両方である。terminal の中の nvim は、画像を描けない。

仕事の分け方は、[D49](#d49-大きな見出しはnvim-が空けたセルに-gui-が描く) と同じにする。

- プラグインが、画像に要るセルを、extmark で grid の中に空け、印を付ける。空けるのは、ふつうは窓に限った namespace の `virt_lines` である。
- GUI は、印の付いたセルに、そのセルが受け持つ画像の部分を描く。
- GUI は、窓も、スクロールも、markdown も知らない。どのファイルが画像かも知らない。
- 画像のファイルを 1 つだけ開く場合と、markdown の中の画像の違いは、プラグインの中にしかない。
- プラグインは、GUI とは別の公開リポジトリとして、gitusp の下に作る。参照のプラグインは [gitusp/image-preview.nvim](https://github.com/gitusp/image-preview.nvim) である。

各セルは、画像の中の自分の位置を持つ ([D56](#d56-画像の中の位置はセルの文字列で伝える))。プラグインが空けたセルの矩形を、置き場所と呼ぶ。置き場所の一部が見えなくても、GUI は、見えるセルの部分を描ける。`virt_lines` がどう切れるかを、プローブで確かめた。

- 2026-12-05 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で、nvim 0.12.7 を `--embed --clean -n -i NONE` で起動した。
- `{ext_linegrid = true, ext_hlstate = true, rgb = true}` で、40 × 12 の grid として attach した。
- 各 1 回である。プローブのスクリプトは一時的なもので、コミットしていない。

| 試したこと | 結果 |
|---|---|
| 3 行目の下に 4 行の `virt_lines` を置き、先頭から `<C-e>` を 4 回送る | 置き場所の行 1 から 3 が窓の上端に残り、行 0 は消えた。上が切れる |
| 文字の行が 10 行の窓で、7 行目の下に 4 行を置く | 置き場所の行 0 から 2 だけが描かれた。下が切れる |
| 幅 2 列、高さ 4 行の float を、editor の行 3、列 0 に開き、置き場所に重ねる | 印の付いたセルは、列 2 から始まった |
| 同じバッファで `:vsplit` する | 置き場所の行が、同じ grid の行に 2 回出た |
| `:2,5fold` | 置き場所の行が隠れた |
| `nowrap` で `zl` を 3 回送る | 既定の `virt_lines_overflow` では、置き場所は動かなかった。`"scroll"` では動き、左の 3 列を失った |
| `nvim__ns_set` で、2 つの namespace を vsplit の 2 つの窓に 1 つずつ限る | 左の窓に 2 行 × 4 列、右の窓に 4 行 × 8 列が、同じ grid に出た |

- どの場合も、見えるセルは、画像の中の自分の位置を持ったまま届く。GUI は、セルごとに部分を描けばよい。
- 窓に限らない `virt_lines` は、同じバッファのすべての窓に出る。窓の幅が違えば、画像に要る列の数も違う。そこで、プラグインは窓ごとに namespace を分け、`nvim__ns_set` で 1 つの窓に限る。
- `nvim__ns_set` は、名前が `nvim__` で始まる、安定と約束されていない API である。プラグインは、この API がなければ何もしない。

次の案は採らなかった。

- プラグインが、画面の絶対座標を GUI に送る。image.nvim の形である。プラグインが、スクロール、float、窓の移動を追うことになる。GUI は `ext_multigrid` を使わないので、何が画像を覆っているかを知れない。
- kitty の graphics protocol を、`nvim_ui_send` から読む。`nvim_ui_send` は 0.12 で入った API で、`stdout_tty` を持つ UI に `ui_send` イベントを送る。nvim 0.12.7 には `nvim_ui_send` があり、`vim.ui.img` は nil だった。今ある画像のプラグインが動くかもしれないが、確かめていない。GUI は、protocol の転送、分割、削除、問い合わせを実装することになる。[philosophy.md の原則](philosophy.md#原則) の「小さく保つ」に合わない。
- Quick Look のように、別のウィンドウに画像を出す。markdown の中の画像を、本文の中で見られない。

## D56 画像の中の位置は、セルの文字列で伝える

GUI は、画像のセルごとに、どの画像のどの部分を描くかを知る必要がある。印は、[D50](#d50-倍率の印はext_hlstate-で届くグループの名前で伝える) と同じく、`ext_hlstate` で届くグループの名前 `NeovimGuiImage` にする。位置は、セルの文字列に入れる。

- 文字列は、空白 1 つと、U+0300 から U+036F の結合文字 8 つである。
- 結合文字 2 つで、112 進の 2 桁の数を 1 つ表す。数は、画像の id、置き場所の中の行、置き場所の中の列、置き場所の幅の 4 つである。
- 各数の範囲は、0 から 12543 である。
- 結合文字は、前の空白と同じセルに入る。セルの幅は 1 のままである。
- 文字列は 17 バイトである。
- 置き場所の幅も入れるのは、GUI が、画像を描く幅をセルだけから決めるためである ([D58](#d58-画像は自然な大きさを超えずにmipmap-から描く))。

結合文字がセルにどう届くかを、プローブで確かめた。

- 条件は、[D55](#d55-画像はnvim-が空けたセルに-gui-が描く) のプローブと同じである。
- `virt_lines` に、空白と結合文字を置いた。16 の場合を、各 1 回試した。

| 試したこと | 結果 |
|---|---|
| 空白と、2 バイトの結合文字 15 個。合わせて 31 バイト | 1 つのセルに入り、文字列は変わらなかった |
| 空白と、2 バイトの結合文字 16 個 | 31 バイトに切られた |
| 空白と、4 バイトの異体字セレクタ (U+E0100 から) | 29 バイトに切られた。異体字セレクタは 7 個残った |
| `ambiwidth=double` で同じこと | 同じ結果だった。セルの幅は 1 のままだった |

- どの場合も、次のセルは変わらなかった。
- nvim は、1 つのセルの文字列を 31 バイトまで持つ。17 バイトは、その中に収まる。

次の案は採らなかった。

- 行と列を、グループの名前に入れる。たとえば、`NeovimGuiImage1` と `NeovimGuiImageRow000` である。プローブでは、`virt_lines` の chunk に 2 つのグループを付けると、セルの `info` に 2 つの名前がこの順に並んだ。`kind` は `syntax` だった。名前は届く。
- ただし、置き場所の行の数と幅は、窓の大きさが変わるたびに変わる。そのたびに、グループを作り直すことになる。
- グループの数にも上限がある。headless の nvim で `nvim_set_hl` を繰り返すと、19603 個目の新しいグループで E849 になった。作れたのは 19602 個である。1 回である。

## D57 セルの大きさは、client info の属性で知らせる

プラグインは、画像に空けるセルの数を決めるために、セルの大きさを知る必要がある。セルの大きさは、GUI だけが知っている。フォントか表示倍率が変わると、セルの大きさも変わる。

GUI は、セルの大きさのポイント数を、`nvim_set_client_info` の `attributes` に入れる ([D51](#d51-プラグインは約束を-client-info-の属性で確かめる))。

- キーは `neovim_gui_cell_width` と `neovim_gui_cell_height` である。値は、`"7"` や `"7.5"` のような 10 進の文字列である。`attributes` は、文字列から文字列への map だからである。
- 画像の約束の版は、キー `neovim_gui_image` に入れる。版の規則は、`neovim_gui_scale` と同じである。
- セルの大きさが変わったら、GUI は `SetClientInfo` を送り直す。nvim は、`ChanInfo` の autocmd を起こす。プラグインは、GUI のチャンネルの `ChanInfo` で、すべての画像を置き直す。
- 後から読み込まれたプラグインも、`nvim_get_chan_info` で今の値を読める。
- 単位はポイントである。プラグインは、画像の大きさもポイントで受け取る ([D58](#d58-画像は自然な大きさを超えずにmipmap-から描く))。列の数は 2 つの比で決まるので、プラグインは表示倍率を知らなくてよい。

送り直しを、プローブで確かめた。

- 条件は、[D55](#d55-画像はnvim-が空けたセルに-gui-が描く) のプローブと同じである。1 回である。
- 2 つ目の `nvim_set_client_info` で、`attributes` の値を変えた。
- `ChanInfo` は 1 回起きた。`v:event.info.client.attributes` と `nvim_get_chan_info` は、どちらも新しい値を返した。

[D58](#d58-画像は自然な大きさを超えずにmipmap-から描く) の試作でも確かめた。

- 実行の途中で、セルが 14 × 28 ピクセルから 22 × 42 ピクセルになるように、フォントを変えた。
- GUI は、属性を `"11"` と `"21"` にして送り直した。nvim は `ChanInfo` を 1 回起こした。
- プラグインが置き直すまで、各画像は、置き場所の幅 × 新しいセルの幅で描かれ、一番下の行が切れた。

`nvim_ui_try_resize` と `nvim_set_client_info` を続けて送るときの順を、プローブで確かめた。

- 2026-12-07 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、nvim 0.12.7 で確かめた。nvim は golden.py と同じ引数で起動した。
- 40x8 で attach し、セルの幅を `"7"` にした。その後に、60x12 の `nvim_ui_try_resize` と、セルの幅を `"8"` にした `nvim_set_client_info` を送った。
- 送り方を 3 つ比べた。2 つの要求を 1 回の write で送る。2 回の write で続けて送る。1 つ目の返事を待ってから、2 つ目を送る。
- `ChanInfo` の autocmd は、そのときの `&columns` と `&lines` を記録した。`VimResized` の autocmd は、そのときに `nvim_get_chan_info` が返すセルの幅を記録した。
- 各条件 5 回である。

| 先に送った要求 | 送り方 | `ChanInfo` が見た大きさ | `VimResized` が見たセルの幅 |
|---|---|---|---|
| `nvim_ui_try_resize` | 3 つとも | 60x12 が 5 回 | `"7"` が 5 回 |
| `nvim_set_client_info` | 1 回の write | 60x12 が 5 回 | `"8"` が 5 回 |
| `nvim_set_client_info` | 2 回の write | 60x12 が 3 回、40x8 が 2 回 | `"8"` が 5 回 |
| `nvim_set_client_info` | 返事を待つ | 40x8 が 5 回 | `"8"` が 5 回 |

- nvim は、`ChanInfo` を要求の後に起こす。2 つの要求が一緒に届けば、`nvim_set_client_info` が先でも、`ChanInfo` は新しい大きさを見る。
- 2 つの要求の間が空くと、`ChanInfo` は古い大きさを見る。2 回の write では、どちらになるかが回ごとに変わった。`ChanInfo` だけを記録した別の 5 回では、60x12 が 4 回、40x8 が 1 回だった。
- `nvim_ui_try_resize` を先に送れば、どの送り方でも、`ChanInfo` は新しい大きさを見た。そこで、GUI は `TryResize` を先に送る ([セルの大きさ](spec.md#セルの大きさ-r101-r102))。
- `nvim_ui_try_resize` が先のときは、1 回の write でも、`VimResized` は古い幅を見た。nvim は、`VimResized` を、次の要求を扱う前に起こす。
- そのため、`VimResized` が見たセルの幅で、nvim が 2 つの要求を受け取った順がわかる。どの送り方でも、`nvim_ui_try_resize` が先なら `"7"`、`nvim_set_client_info` が先なら `"8"` だった。[接続テスト](testing.md#cratesapp-の接続テスト) は、これで順を確かめる。

次の案は採らなかった。

- load の返事に、セルの大きさを入れる。フォントが変わると、古い値のまま残る。
- セルの大きさが変わったときだけ、User autocmd で知らせる。後から読み込まれたプラグインは、今の値を読めない。
- GUI が `vim.g` の変数を書く。[D51](#d51-プラグインは約束を-client-info-の属性で確かめる) で採らなかったのと同じ理由である。要求が増え、UI が 2 つ attach したときに、どちらの UI の値かがわからない。

## D58 画像は、自然な大きさを超えずに、mipmap から描く

画像を描く大きさと、テクスチャの読み方を、使い捨ての試作で決めた。

- 試作のブランチは `proto/image-cells` で、コミットは `8ba5321` と `1bec5f0` である。main には入れない。
- 試作の GUI は、同じブランチの `crates/app/src/image.rs`、`frame.rs`、`renderer.rs` である。プラグインは `proto/image/plugin.lua` である。
- 測ったのは、同じブランチの `crates/app/tests/image_proto.rs` である。AppKit テストと同じく GUI を動かし、GUI のウィンドウを撮った。

条件は次のとおりである。

- 2026-12-05 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で測った。表示倍率は 2 で、パネルは 3840 × 2560 ピクセルである。
- nvim は 0.12.7 で、`--clean -n -i NONE` で起動した。
- `guifont` は既定の `SF Mono,Menlo,Monaco,Courier New,monospace`、`linespace` は 0 である。セルは 14 × 28 ピクセルで、7 × 14 ポイントである。
- 4 回動かした。測った値の行は、4 回ともバイト単位で同じだった。

### 自然な大きさ

画像の大きさの決め方を、2 つ比べた。

- 規則 P は、画像のピクセル数を、画像の DPI でポイントに直す。大きさは `ピクセル数 × 72 / DPI` ポイントである。この大きさを、自然な大きさと呼ぶ。
- 規則 X は、画像の 1 ピクセルを、画面の 1 ピクセルに描く。

- 144 DPI で保存した 560 × 336 ピクセルのウィンドウの画像は、規則 P で、置き場所の幅が 40 列になった。560 × 336 ピクセルで描かれ、画素の 100% が元の画像と一致した。
- 同じ画素を 72 DPI で保存した画像は、規則 P で 2 倍に描かれた。置き場所の幅は 80 列だった。規則 X では 1 倍に描かれた。
- macOS のスクリーンショットは、DPI を持つ。この Mac で撮った 1 枚を、使う人が `sips` で読んだ。幅は 4064 ピクセルで、144 DPI だった。規則 P では 2032 ポイントで、撮った画面の上の大きさと同じである。

規則 P を選んだ。

- 規則 X では、72 DPI の画像が、ブラウザの半分の大きさになる。表示倍率 2 の画面だからである。
- 規則 X では、load の返事に、画像のピクセル数も入れることになる。プラグインは、セルの大きさもピクセルで知る必要がある。
- DPI は、ImageIO の横の DPI (`kCGImagePropertyDPIWidth`) を、縦にも使う。値がなければ 72 とする。

### 自然な大きさを上限にする

列の数は整数なので、置き場所の幅は、ふつう自然な幅より広い。

- 置き場所の幅ちょうどに引き伸ばすと、ほとんどの幅でぼける。144 DPI の 567 × 341 ピクセルの画像を、置き場所の幅 41 列に引き伸ばした。倍率は 1.0123 倍だった。画素の 83.3% が元の画像と一致し、成分の差の最大は 117 だった。文字は、目で見てぼけていた。
- 描く幅を `min(置き場所の幅のピクセル数, 自然な幅のピクセル数)` にすると、画素の 100% が元の画像と一致した。最後の列のセルに残った 7 ピクセルは、背景だった。
- そこで、画像は、自然な大きさより大きく描かない。窓より広い画像は、参照のプラグインが置き場所の幅を窓の文字の幅にするので、縮めて描かれる。

### mipmap

画像を縮めると、テクスチャの何個もの画素が、画面の 1 ピクセルに入る。テクスチャの読み方を、2 つ比べた。

- linear は、level 0 だけを、線形に補間して読む。
- mipmap は、mip level を作り、level の中も level の間も、線形に補間して読む。

文字を含むウィンドウの画像を縮めて描いた。面積の平均で作った基準の画像との差を、成分ごとの差の平均で比べた。

| 縮める倍率 | linear | mipmap |
|---|---|---|
| 3.03 倍 | 1.697 | 1.485 |
| 5.06 倍 | 3.300 | 1.687 |

- 撮った画像を目で見ると、linear は、3 倍で字の線が抜けた。`digits(id)` が `digits(ic)` と読めた。5 倍では、ほとんどの文字が消えた。mipmap では、どちらも読めた。
- 1 倍と拡大では、2 つは同じ画素になった。
- そこで、mipmap で読む。

切れ端の境目に継ぎ目が出ないかも、linear と mipmap の両方で確かめた。倍率は、画像の 1 ピクセルを画面の何ピクセルに描くかである。

- 72 DPI の 301 × 157 ピクセルの単色の画像を、置き場所の幅 43 列 (2.0 倍) で描いた。602 × 314 ピクセルの中に、背景の色の画素も、ほかの色の画素も 0 個だった。13 列 (0.6 倍) でも、182 × 94 ピクセルの中に 0 個だった。
- 512 × 384 ピクセルの階調の画像を、37 列 (1.012 倍) で描いた。CPU で計算した双線形補間の画像との差は、セルの境目の隣の画素で平均 0.238、セルの中の画素で平均 0.237 だった。最大は、どちらも 1 段だった。97 列 (2.65 倍) では、0.237 と 0.236 で、最大はどちらも 1 段だった。
- 同じ階調の画像を、11 列 (約 3.3 倍の縮小) で描いた。境目をまたぐ色の段差は、ほかの位置の段差の範囲の中にあった。最大も同じだった。
- 継ぎ目は出なかった。

### 試作になかったこと

次のことは、試作になかった。本番で作るときに確かめた。結果は、[実装で確かめたこと](#実装で確かめたこと) にある。

- 画像を読む時間と、テクスチャに入れる時間は、測っていない。
- 試作は `CGImageSourceCreateImageAtIndex` で読んだ。本番は `CGImageSourceCreateThumbnailAtIndex` で読み、EXIF の向きを直し、長いほうの辺を 16384 ピクセルまでに縮める。16384 ピクセルは、Apple silicon の Metal の 2D テクスチャの一辺の上限である。この読み方は試していない。上限より小さい画像が大きくならないことも、確かめていない。
- 試作は、画素を sRGB に変えた。広い色域の画像の色は、sRGB の範囲に切られた。これでよいかは、画面で見て決める。

### 実装で確かめたこと

試作になかったことを、本番の読み方で確かめた。

- 2026-12-05 に、Apple M2 Pro (Mac14,12)、メモリ 16 GB、macOS 27.0.1 で確かめた。
- nvim は動かしていない。ImageIO、CoreGraphics、Metal だけを動かした。
- 確かめるためのスクリプトとコードは一時的なもので、コミットしていない。

ImageIO の読み方は、swift のスクリプトで確かめた。

- 画像は、CoreGraphics で作り、ImageIO で書いた。
- 3 回動かし、3 回とも同じ大きさになった。

true の `kCGImageSourceCreateThumbnailFromImageAlways` は、要る。

- 1200 × 800 ピクセルの JPEG を、`kCGImageDestinationEmbedThumbnail` でサムネイルを埋め込んで書いた。
- 16384 の `kCGImageSourceThumbnailMaxPixelSize` だけを渡すと、埋め込まれた 160 × 106 ピクセルのサムネイルが返った。
- true の `kCGImageSourceCreateThumbnailFromImageAlways` も渡すと、1200 × 800 ピクセルの画像が返った。

16384 の `kCGImageSourceThumbnailMaxPixelSize` は、長いほうの辺を 16384 ピクセルまでに縮めた。小さい画像は、大きくしなかった。

- 20000 × 10 ピクセルの PNG は、16384 × 8 ピクセルになった。
- 560 × 336 ピクセルの PNG と、64 × 32 ピクセルの JPEG は、同じ大きさのままだった。

`kCGImageSourceCreateThumbnailWithTransform` は、EXIF の向きを直した。向き 5 から 8 の 64 × 32 ピクセルの JPEG は、32 × 64 ピクセルになった。

ただし、この値は、横と縦の DPI が違う画像の大きさも変えた。560 × 336 ピクセルの画像を読んだ大きさは、次のとおりである。

| 形式 | 横の DPI | 縦の DPI | `kCGImageSourceCreateThumbnailWithTransform` あり | なし |
|---|---|---|---|---|
| PNG | 144 | 72 | 467 × 560 | 560 × 336 |
| PNG | 72 | 144 | 560 × 168 | 560 × 336 |
| JPEG | 144 | 72 | 467 × 560 | 560 × 336 |
| TIFF | 144 | 72 | 560 × 336 | 560 × 336 |

- 467 × 560 ピクセルの縦横の比は、横と縦の DPI で直した比である。高さは、336 ピクセルから 560 ピクセルに増えた。
- TIFF の大きさは、変わらなかった。
- 向き 6 で、横 144、縦 72 DPI の 64 × 32 ピクセルの JPEG は、32 × 64 ピクセルになった。向きを直しただけで、比は変わらなかった。
- そのため、この値は、2 つの規則に合わない。1 つは、上限より小さい画像を元の大きさのまま読む規則である。もう 1 つは、縦にも横の DPI を使う自然な大きさの規則である。467 × 560 ピクセルのテクスチャと、280 × 168 ポイントの自然な大きさは、縦横の比が違う。

そこで、`kCGImageSourceCreateThumbnailWithTransform` を渡さず、EXIF の向きは GUI が直すことにした。

- この値を渡さなければ、上の表のどの画像も、560 × 336 ピクセルで読めた。向きのある JPEG も、64 × 32 ピクセルのまま読めた。
- 向きは、`kCGImagePropertyOrientation` で読める。向き 1 から 8 の JPEG と、向き 6 の HEIC は、書いた向きの値で読めた。
- 横と縦の DPI が違う画像は、画素を正方形として描く。

読む時間とテクスチャに入れる時間は、本番の `image::read` と `image::texture` で測った。

- `crates/app/src/image.rs` に一時的なテストを足し、`cargo test --release` で動かした。`[profile.release]` の `lto = true` も効いている。
- 同じマシンでほかの処理が動いていて、1 分の load average は 2.07 から 2.08 だった。
- 1 つのプロセスで、下の 5 つのファイルを 1 回ずつ読み、テクスチャにした。プロセスを 7 回動かし、回ごとにファイルの順を 1 つずつずらした。
- 各プロセスは、5 つのファイルの前に、560 × 336 ピクセルの PNG を 1 回読んだ。表の「プロセスの最初」の行は、この 1 回である。
- `image::texture` の時間は、`replaceRegion` と、mipmap を作るコマンドに分けた。コマンドの時間は、commit の前にコマンドバッファを作ってから、終わるのを待ち終えるまでである。GPU の時間は、コマンドバッファの `GPUStartTime` から `GPUEndTime` までである。
- どの回も、level 0 の画素は、`image::read` の画素とバイト単位で一致した。

| ファイル | 中身 | ピクセル | ファイルの大きさ | DPI |
|---|---|---|---|---|
| 小さな PNG | 下の PNG の左上を切った | 560 × 336 | 32,553 バイト | 144 |
| PNG | このリポジトリの `crates/app/src/frame.rs` の先頭の 220 行を、Menlo の 28 ポイントで、暗い地に左右 2 段で書いた。`magick` で作った。8 ビットの RGB で、色のプロファイルはない | 4064 × 3260 | 924,567 バイト | 144 |
| JPEG | macOS の壁紙 `Sonoma.heic` の中央を切り、`sips` で品質 85 の JPEG にした。Display P3 のプロファイルを持つ | 4064 × 3260 | 1,510,605 バイト | 72 |
| 横長の PNG | 上の PNG を、横に 5 つ並べた | 20320 × 3260 | 1,430,191 バイト | 144 |
| 横長の JPEG | 上の JPEG を、横に 5 つ並べた。`magick` で品質 85 にした | 20320 × 3260 | 2,409,737 バイト | 72 |

7 回の最小から最大である。単位は ms である。

| ファイル | `image::read` | `replaceRegion` | mipmap のコマンド | mipmap の GPU | `image::texture` の全体 |
|---|---|---|---|---|---|
| 小さな PNG (プロセスの最初) | 3.62–3.96 | 0.08–0.10 | 3.53–4.19 | 0.07–0.09 | 3.68–4.38 |
| 小さな PNG | 2.02–2.26 | 0.08–0.09 | 0.56–1.82 | 0.07–0.08 | 0.69–1.98 |
| PNG | 121.0–129.3 | 5.63–7.40 | 2.09–5.52 | 0.56–0.60 | 8.19–12.72 |
| JPEG | 76.4–88.0 | 5.21–6.14 | 2.23–2.72 | 0.56–0.62 | 7.74–8.73 |
| 横長の PNG | 820.0–848.4 | 22.8–25.3 | 5.80–7.38 | 1.37–1.65 | 29.1–31.7 |
| 横長の JPEG | 562.5–594.7 | 19.2–24.9 | 5.95–6.66 | 1.58–1.64 | 25.7–31.6 |

- 4064 × 3260 ピクセル以上の画像では、同じ回の読む時間は、テクスチャに入れる時間の 8.9 倍から 28.9 倍だった。
- `image::read` は、横長の PNG と JPEG を、16384 × 2629 ピクセルにした。ほかの 3 つは、元の大きさのまま読んだ。
- 横長の PNG の自然な大きさは、10160 × 1630 ポイントだった。横長の JPEG は、20320 × 3260 ポイントだった。どちらも、元のピクセル数からの値である。
- mipmap の GPU の時間は、どれも 1.65 ms 以下だった。コマンドの時間の残りは、GPU に渡して終わりを待つ時間である。
- プロセスの最初のコマンドは、3.5 ms 以上かかった。

何が時間を決めるかを、`sample` で見た。表とは別のプロセスで、1 つのファイルを続けて読ませ、3 秒ずつ見た。割合は、待っていないスレッドのサンプルに対する値である。

- PNG では、63% が libpng と zlib だった。復号は、`image::read` を呼んだスレッドの上で行われていた。
- 横長の PNG では、48% が libpng と zlib で、22% が CoreGraphics の縮小 (`resample_horizontal` と `resample_vertical`) だった。
- JPEG は、ハードウェアで復号されていた。ImageIO の `AppleJPEGReadPlugin::createImageBlockSetWithHardwareDecode` を通っていた。CPU では、Display P3 から sRGB への色の変換 (vImage の表引きと行列の積) が 27% だった。
- `replaceRegion` の中では、Metal の AGX のドライバーが、テクスチャを圧縮した形に書いていた。

main は、このどれも行わない (R10.11)。

- 読むことと、テクスチャを作ることは、画像のスレッドで行う。
- そのため、これらの時間は、load から返事までを延ばすが、画面とキー入力を待たせない。
- 横長の PNG では、同じ回の読む時間とテクスチャの時間を合わせて、849 から 879 ms だった。

本物の GUI でも、大きな画像を読む間に、キーが遅れないことを確かめた。

- 2026-12-06 に、同じ Mac で、release ビルドの GUI を動かした。ディスプレイは MateView で、3840 × 2560 ピクセル、表示倍率 2 である。
- nvim は 0.12.7 で、`--clean -n -i NONE` で起動した。`guifont` は既定、`linespace` は 0 で、セルは 7 × 14 ポイントである。
- 確かめるためのテストとプラグインは一時的なもので、コミットしていない。
- 画像は、20320 × 3260 ピクセル、144 DPI、2,370,050 バイトの PNG である。上の表の横長の PNG とは、中身が違う。
- insert モードで、`a` のキーを 10 ms ごとに 250 回送った。load と同時に送り始める回と、load のない回を、交互に 3 回ずつ動かした。
- キーの遅れは、キーを送ってから、`Ui` の行にその文字が出るまでの時間である。テストは、約 1 ms ごとに main のキューを通して `Ui` を見た。

単位は ms である。

| 回 | キーの数 | 最小 | 中央値 | 90% | 最大 |
|---|---|---|---|---|---|
| load あり | 750 | 0.60 | 1.47 | 3.27 | 9.50 |
| load あり、返事より前に送ったキー | 480 | 0.60 | 1.30 | 1.85 | 9.50 |
| load なし | 750 | 0.62 | 2.37 | 3.50 | 45.63 |

- load なしの最大の 45.63 ms は、最初の回のものだった。2 回目と 3 回目の最大は、4.79 ms と 3.90 ms だった。
- load のある回で、テストが main のキューに送ったブロックが返るまでの時間は、最大 6.64 ms だった。
- 返事は、load から 1579 から 1607 ms で届いた。3 回である。
- 読む間のキーの遅れは、load のない回の範囲に収まった。

広い色域の画像を、`image::read` で読んだ。

- 画像は、Display P3 のプロファイルを持つ 672 × 192 ピクセルの PNG である。96 ピクセル四方の色を、2 段に 7 つずつ並べた。
- 上の段には、P3 の値をそのまま書いた。sRGB の外の色である。
- 下の段には、sRGB の色を CoreGraphics で P3 に変えて書いた。sRGB の中の色である。
- 1 回読んだ。どの 96 ピクセル四方も、`image::read` の後は 1 つの値だった。

sRGB の外の色は、次の値になった。計算の値は、P3 の値を線形にし、P3 から sRGB への行列を掛け、0 から 1 に切って、sRGB の値に戻したものである。

| P3 の値 (R, G, B) | `image::read` の sRGB の値 | 計算の値 |
|---|---|---|
| 255, 0, 0 | 255, 0, 0 | 255, 0, 0 |
| 0, 255, 0 | 0, 255, 0 | 0, 255, 0 |
| 0, 0, 255 | 0, 0, 255 | 0, 0, 255 |
| 255, 255, 0 | 255, 255, 0 | 255, 255, 0 |
| 0, 255, 255 | 0, 255, 255 | 0, 255, 255 |
| 255, 0, 255 | 255, 0, 255 | 255, 0, 255 |
| 255, 128, 0 | 255, 119, 0 | 255, 119, 0 |

- 7 色とも、`image::read` の値は、計算の値と一致した。CoreGraphics は、sRGB の外の色を、成分ごとに切った。

sRGB の中の色は、次の値になった。

| sRGB の値 (R, G, B) | P3 に変えた値 | `image::read` の値 |
|---|---|---|
| 255, 255, 255 | 255, 255, 255 | 255, 255, 255 |
| 128, 128, 128 | 128, 128, 128 | 128, 128, 128 |
| 255, 0, 0 | 234, 51, 35 | 255, 0, 0 |
| 0, 255, 0 | 117, 251, 76 | 3, 255, 0 |
| 0, 0, 255 | 0, 0, 245 | 0, 0, 255 |
| 224, 172, 140 | 216, 174, 145 | 224, 172, 140 |
| 50, 100, 200 | 62, 99, 193 | 49, 100, 200 |

- 元の値からのずれは、成分ごとに最大 3 段だった。3 段ずれたのは、緑 (0, 255, 0) が (3, 255, 0) になったものである。ほかの 6 色は、1 段以下だった。
- 3 段のずれは、P3 の 8 ビットに丸めたためである。P3 の (117, 251, 76) を、上と同じ計算で sRGB に戻すと、(3, 255, 0) になる。

同じ画像を画面でも見て、sRGB に切る読み方のままにした。

- 2026-12-06 に、同じ Mac で、release ビルドの GUI に、この画像を描かせた。DPI だけを 144 にしたので、画像の 1 ピクセルを画面の 1 ピクセルに描く。
- ディスプレイは MateView で、3840 × 2560 ピクセル、表示倍率 2 である。`NSScreen` の色空間は sRGB IEC61966-2.1 で、`canRepresent(.p3)` は false だった。
- ウィンドウを撮り、sRGB に直して読んだ。14 色とも、上の 2 つの表の `image::read` の値と一致した。1 回である。
- このディスプレイは、sRGB の外の色を出せない。そのため、この画面では、sRGB に切っても見た目は変わらない。
- 広い色域のディスプレイでは、sRGB の外の色は、色を管理するほかのアプリより淡く出るはずである。この Mac には広い色域のディスプレイがないので、確かめていない。
- sRGB の中の色は、どのディスプレイでも変わらない。
- 画像だけを広い色域で描くには、レイヤーの色空間を変えることになる。レイヤーの色空間は、文字とハイライトの色にも効く ([ビューとレイヤー](spec.md#ビューとレイヤー-r46-r47-r56))。そこで、画像も、ほかと同じ sRGB で描く。

## D59 GUI は、ImageIO が読む画像のファイルだけを読む

プラグインは、画像をパスで GUI に渡す。GUI は、そのファイルを ImageIO で読み、読めた画像だけを描く。

この Mac の ImageIO が読む形式を、`CGImageSourceCopyTypeIdentifiers` で確かめた。2026-12-05 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で、1 回である。

- PNG、JPEG、GIF、HEIC、WebP、TIFF、AVIF は、一覧にある。
- SVG と PDF は、一覧にない。

ただし、`CGImageSourceCreateWithURL` は、この一覧にない PDF も開いた。

- 2026-12-05 に、同じ Mac で、swift のスクリプトで確かめた。3 回とも同じだった。
- CoreGraphics で書いた 100 × 50 ポイントの 1 ページの PDF は、型が `com.adobe.pdf` で、画像の数が 1 だった。
- `CGImageSourceCreateThumbnailAtIndex` は、100 × 50 ピクセルの画像を返した。

GUI は、型の一覧でファイルを選ばない。ImageIO が開けて、画像を返したファイルは、すべて描く ([読み込み](spec.md#読み込み-r103-r104-r109-r1011))。

- 2026-12-05 には、一覧にない型をエラーにすると決めた。2026-12-06 に、PDF も描くことにして、この確認を外した。
- PDF を描けば、プラグインが PDF を画像のファイルに変えずに済む。読み方は変わらない。

一覧にない形式を、GUI と同じ読み方で確かめた。

- 2026-12-06 に、同じ Mac で、macOS 27.0.1 で、swift のスクリプトで確かめた。
- `CGImageSourceCreateThumbnailAtIndex` には、GUI と同じく、true の `kCGImageSourceCreateThumbnailFromImageAlways` と、16384 の `kCGImageSourceThumbnailMaxPixelSize` を渡した。
- 一覧にない形式で、画像を返したのは PDF だけだった。
- SVG、gzip した SVG、EPS、テキストのファイルは、`CGImageSourceCreateWithURL` が開いた。しかし、型がなく、画像の数が 0 で、画像を返さなかった。
- AppKit の `NSImage` は、同じ SVG を読めた。SVG を描くには、ImageIO とは別の読み方が要る。そこで、SVG は描かない。

PDF は、CoreGraphics で書いた。各ページの左半分だけを赤で塗った。時間は、`CGImageSourceCreateThumbnailAtIndex` の時間である。各ファイル 3 回である。

| PDF | 返した画像 | 時間 |
|---|---:|---:|
| 100 × 50 ポイント、1 ページ | 100 × 50 ピクセル | 0.4–0.5 ms |
| 595 × 842 ポイント、1 ページ、24 ポイントの文字あり | 595 × 842 ピクセル | 3.4–3.7 ms |
| 14400 × 14400 ポイント、1 ページ | 14400 × 14400 ピクセル | 321.0–372.7 ms |
| 100 × 50 と 300 × 300 ポイントの 2 ページ | 100 × 50 ピクセル | 5.7–35.7 ms |

- ImageIO は、ページの 1 ポイントを 1 ピクセルにして描いた。
- 2 ページの PDF は、画像の数が 2 で、番号 0 の画像は最初のページだった。
- 塗っていない右半分は、不透明な白だった。画像に alpha はなかった。
- 属性には、ピクセル数も DPI もなかった。そのため、自然な大きさは、ページのポイント数になる。

同じ PDF を、本物の GUI でも描かせた。

- 2026-12-06 に、同じ Mac で、release ビルドの GUI で確かめた。nvim は 0.12.7 で、`--clean -n -i NONE` で起動した。1 回である。
- ディスプレイは MateView で、3840 × 2560 ピクセル、表示倍率 2 である。
- 96 × 64 ピクセルの 4 色の PNG を `sips` で PDF にしたファイルは、96 × 64 ポイントで返り、4 色とも PNG と同じ色に描かれた。
- 文字のある 595 × 842 ポイントの PDF は、1190 × 1684 ピクセルに描かれた。テクスチャの 1 ピクセルを、画面の 2 × 2 ピクセルに広げて描く。
- 24 ポイントの文字は読めた。ただし、縁は窓の文字より柔らかい。
- 縦の線の縁で、背景と文字の間の色のピクセルを数えた。PDF の「H」は、両側とも 4 つだった。窓の文字の「[」は、両側とも 1 つだった。どちらも、画面の 1 行だけを測った。

GUI は、次のものを描かない。

- SVG、数式、mermaid、グラフは、プラグインが画像のファイルに変えてから load する。GUI は、これらを描く仕組みを持たない。
- 動画とアニメーションの GIF は描かない。GIF は、最初のフレームだけを描く。セルの文字列の形は、後で動画を足しても使える。ただし、動画には `flush` の外で描くことが要る。R2.2 と、アニメーションを作らない [philosophy.md のやらないこと](philosophy.md#やらないこと) に合わない。
- 色を選ぶ機能は作らない。ハイライトの `guibg` で、どの色もセルに塗れるからである。
- URL の画像は、プラグインがファイルに保存してから、そのパスを load する。GUI は、ネットワークに触れない。

GUI が持つのは、ラスタの画像を描く経路である。プラグインが画像の中身を渡す方法は、パスだけである。

### 名前付きパイプ

コードの監査で、プラグインが名前付きパイプのパスを load すると、画像のスレッドが止まると指摘された。画像のスレッドは 1 本なので、止まると後の load にも返事をしなくなる。

2026-12-07 に、Apple M2 Pro、macOS 27.0.1 で確かめた。`mkfifo` で作った、書き手のいない名前付きパイプを使った。各 3 回である。

- `CGImageSourceCreateWithURL` は、1.7–2.8 ms で nil を返した。swift のスクリプトで確かめた。
- Rust の `File::open` は、3 秒たっても戻らなかった。GUI は、ImageIO が読めなかったときに、エラーの文を決めるためにこれを呼んでいた。
- `O_NONBLOCK` を付けた `OpenOptions::open` は、0.04–0.13 ms で開けた。

止まっていたのは ImageIO ではなく、エラーの文を決める `File::open` だった。GUI は、エラーの文を決めるときに、ファイルを `O_NONBLOCK` で開く ([読み込み](spec.md#読み込み-r103-r104-r109-r1011))。

- ないファイルと、読む権限のないファイルの文は、`O_NONBLOCK` を付けても同じだった (各 1 回)。
- `crates/app/src/image.rs` の `a_named_pipe_fails_without_holding_up_the_loads_after_it` が、名前付きパイプの後の PNG に返事が届くことを確かめる。

- プラグインがデコードした画素を送る方法と、デコードする前のバイト列を送る方法も考えた。
- どちらも採らなかった。速さを 2 つ測って決めた。

測った条件は、次のとおりである。

- 2026-12-05 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で測った。
- nvim は 0.12.7 で、`--clean -n -i NONE` で起動した。
- 測るためのスクリプトは一時的なもので、コミットしていない。

1 つ目は、nvim の RPC で大きな文字列を送る時間である。

- プラグインの Lua で、1 つの文字列を `vim.rpcnotify` で UI のチャンネルに送った。
- 受け取る側は、`tools/golden/golden.py` の読み手である。GUI の読み手では測っていない。
- 各 3 回である。

| 大きさ | nvim が `vim.rpcnotify` で止まった時間 | 読み終えるまでの時間 |
|---|---|---|
| 1.66 MB | 0.4 から 0.8 ms | 2.2 から 3.2 ms |
| 32.5 MB | 9.8 から 10.8 ms | 39 から 49 ms |

2 つ目は、4064 × 3260 ピクセルの PNG をデコードする時間である。

- ファイルは 1.63 MB で、RGBA に展開すると 53 MB になる。
- `magick` で RGBA に展開して stdout に書くと、0.18 秒だった。5 回とも同じだった。
- ImageIO で RGBA に展開すると、212 から 227 ms だった。swift のスクリプトで、5 回測った。

この 2 つから、次のように決めた。

- デコードの時間は、プラグインで読んでも GUI で読んでも、ほとんど変わらない。
- デコードした画素を送ると、53 MB が nvim の main と pipe を通る。1 つ目の測定から比例で見積もると、nvim は約 16 ms 止まり、後ろの redraw は約 65 から 80 ms 待つ。これは見積もりで、測っていない。
- 動画のフレームを送ると、30 fps で 1 秒に約 1.6 GB になる。1 つ目の測定の pipe の速さは、1 秒に約 0.7 から 0.8 GB である。
- デコードする前のバイト列なら、数 MB でも数 ms で届く。それでも、ファイルの画像を送るなら、パスのほうが nvim の main も pipe も使わない。
- パスで渡すと、GUI の画像のスレッドがファイルを読んでデコードする。nvim の main と pipe を通るのは、短い通知だけである。
- パスで渡せないのは、nvim が別のマシンで動くときだけである。GUI は nvim を自分で起動するので (R1.1)、その場合はない。

load の後は、id の画像は変わらない。

- ファイルが変わったら、プラグインは新しい id で load し直す。
- GUI は、`flush` のときにしか描かない (R2.2)。使っている id の画像を差し替えても、次の `flush` まで画面に出ない。
- プラグインは、load の返事が届いてからセルを置く。そのため、画像のないまま画像のセルを描くフレームはない。
- GUI が持たない id を指すセルは、ただの空白のセルとして描く。

## D60 置き場所の幅は、プラグインが選ぶ

約束は、置き場所の幅 C から高さ R を決める式だけを決める。C の選び方は、プラグインが決める ([置き場所](spec.md#置き場所))。

- GUI は窓を知らない ([D55](#d55-画像はnvim-が空けたセルに-gui-が描く))。画像を窓に収めるかどうかを、GUI は決められない。
- GUI は、どの C の置き場所も、同じ規則で描く ([描き方](spec.md#描き方-r107-r108-r1010))。C の選び方を変えても、GUI の描き方は変わらない。
- R は、C から約束の式で決める。R が GUI の描く高さより小さいと、画像の下が切れる。

この節は、初めは「置き場所は、窓の文字の高さより 1 行低くする」だった。

- そのときの約束は、窓の文字の幅と高さから C を決める式まで決めていた。
- GitHub PR #130 で、窓より背の高い画像を窓の文字の高さ − 1 行に収めるため、式に fit の項を足した。nvim が、窓に文字の行を 1 行は残すからである。
- その後、fit の項で収めても、ほかのプラグインの `virt_lines` があると、全体が見えない場合が見つかった。image-preview.nvim の [issue #4](https://github.com/gitusp/image-preview.nvim/issues/4) である。
- 直すには、C の選び方を変えることになる。GUI の描き方は変わらないのに、約束を変えることになる。
- そこで、C の選び方を約束から外した。fit の項と、nvim が置き場所のどの行を描くかの測定は、image-preview.nvim の [design.md](https://github.com/gitusp/image-preview.nvim/blob/main/docs/design.md) に移した。

約束の版は上げない。前の式で C を選ぶプラグインの置き場所も、今の約束に従うからである。

## D61 GUI が起こす User autocmd は、modeline を適用し直さない

コードの監査で、画像の返事が、人が変えたオプションを戻すと指摘された。`nvim_exec_autocmds` は、合う autocmd が動いた後に、現在のバッファの modeline を適用し直す。nvim 0.12.7 の `:help nvim_exec_autocmds()` は、`modeline` の既定を true と書いている。GUI は、`ImageLoaded` と `ImageFailed` の返事と、`open.lua` の `NeovimGuiOpen` を、この既定のまま実行していた。

2026-12-07 に、Apple M2 Pro、macOS 27.0.1、nvim 0.12.7 で確かめた。nvim は `--clean -n -i NONE --headless` で起動した。各条件 3 回で、3 回とも同じ結果だった。

- ファイルは、1 行目が `vim: ts=3` の modeline である。
- 画像の条件では、ファイルを開いて `:set ts=5` を実行し、`NeovimGuiImage` の `nvim_exec_autocmds` を実行した。
- 開く条件では、`NeovimGuiOpen` の autocmd が `:edit` でファイルを開き、`tabstop` を 7 にした。autocmd には `nested = true` を付けた。

| 条件 | `modeline` を渡さない | `modeline = false` |
|---|---|---|
| 画像、合う autocmd あり | `ts=3` | `ts=5` |
| 画像、合う autocmd なし | `ts=5` | `ts=5` |
| 開く | `ts=3` | `ts=7` |

- 合う autocmd がなければ、modeline は適用し直されなかった。画像を置くプラグインは `NeovimGuiImage` の autocmd を持つので、返事のたびに適用し直される。
- 開く条件では、autocmd が終わった後に、modeline がもう一度適用された。そのため、autocmd が開いた後に決めた値が戻った。
- `tabstop` を変えない autocmd で開くと、`modeline = false` でも `ts=3` になった。開いたファイルの modeline は、`:edit` の読み込みで適用される。

GUI は、この 3 つの `nvim_exec_autocmds` に `modeline = false` を渡す ([nvim に送る要求](spec.md#nvim-に送る要求-r21))。GUI の返事と Finder からのパスは、バッファの中身を変えないからである。`crates/app/src/session.rs` の `the_gui_autocmds_do_not_apply_the_modeline_again` が、本物の nvim で両方の経路を確かめる。

## D62 nvim_input が受け付けなかった分は送り直さない

コードの監査で、長い `insertText` の後ろが、何も知らせずに失われると指摘された。nvim 0.12.7 の `:help nvim_input()` は、返事を実際に書いたバイト数とし、buffer が満ちると要求より少なくなると書いている。GUI は、この返事を読まない。

2026-12-07 に、Apple M2 Pro、macOS 27.0.1、nvim 0.12.7 で測った。nvim は `--clean -n -i NONE --headless` で起動した。各条件 3 回で、3 回とも同じ値だった。

Lua から `vim.api.nvim_input` を、1 つの `-c` の中で続けて呼んだ。nvim は、その間に入力を読まない。

| 送ったもの | 受け付けたバイト数 |
|---|---|
| `a` を 32,768 個 | 16,368。続く `b` は 0 |
| `a` を 10,000 個、続けて `b` を 10,000 個 | 10,000、続けて 6,368 |
| `<LT>` を 5,000 個 (20,000 バイト) | 20,000 |
| `あ` を 6,000 個 (18,000 バイト) | 16,368 |
| `<Up>` を 6,000 個 (24,000 バイト) | 21,824 |

`--embed` の nvim の stdin にも、`nvim_input` の要求を 3 つ続けて書いた。1 つ目は `a` を 32,768 個、2 つ目は `b`、3 つ目は `あ` を 10 個である。返事は、16,368、0、0 だった。

- 上限は、記法を展開した後の 16,368 バイトである。`<LT>` は 1 バイトとして数えられた。`<Up>` の 21,824 バイトは 5,456 個分で、1 個を 3 バイトとすると 16,368 バイトになる。
- nvim がまだ読んでいない入力は、同じ上限を分け合う。上限に達した後の `nvim_input` は、何も受け付けない。

GUI が `nvim_input` で送るのは、キーと `insertText` の文字列だけである。貼り付けは `<D-v>` として送り、init.lua が `nvim_paste` に割り当てる ([philosophy.md のやらないこと](philosophy.md#やらないこと))。

- 1 回のキーは、展開すると数バイトである。人が打つ速さで上限に届くには、nvim が入力を読まない間に、数千回キーを打つ必要がある。
- 1 回の `insertText` で上限に届くには、ひらがなで 5,456 文字が要る。GUI の使い方で、これより長い確定が届く経路は見つかっていない。

GUI は、受け付けなかった分を送り直さない。

- 送り直すには、受け付けなかった分を持ち、返事を待ってから送る。その間に押されたキーも、その後ろに並べる。
- 返事を待つ間に送る `SetFocus` や `TryResize` は、並べたキーより先に nvim に届く。キーとの順序が、今と変わる。
- 届く経路が見つかっていない問題のために、この順序を変えない。[philosophy.md の原則](philosophy.md#原則) の 5 に合わせる。長い `insertText` が届く経路が見つかったら、送り直しを作る。

## D63 画素を描く bitmap は、CoreGraphics に確保させる

GitHub issue #140 で、画像を unload しても、画素を描いた配列と同じ大きさのメモリがプロセスに残ると報告があった。16384 × 16384 の画像では、約 1 GiB である。

画像のスレッドは、Rust の `Vec` に画素を描いていた。テクスチャの level 0 に入れた後で、その `Vec` を手放していた。手放したメモリが残る理由を、swift のスクリプトで確かめた。

- 2026-12-07 に、Apple M2 Pro、macOS 27.0.1 で、1 回である。
- 8192 × 8192 × 4 バイト (256 MiB) を確保し、埋めて手放した。各段階で `vmmap --summary` を読んだ。
- swift の配列は、`Malloc Large` の領域にあった。手放した後は `Malloc Large (empty)` になり、256 MiB が resident と dirty のまま残った。`vmmap` の `Physical footprint` も `258.8M` のままだった。
- `CGBitmapContextCreate` に NULL を渡した bitmap は、malloc の領域ではなく、`CG Image` の領域にあった。context を手放すと、この領域はなくなった。`Physical footprint` は `2720K` に戻った。

malloc が、手放した大きなブロックをいつ OS に返すかは、調べていない。返るときと残るときがある。issue #140 の swift のスクリプトでは、malloc と calloc のブロックは返った。直す前の GUI でこの issue を再現したときも、1 回目の unload では返り、2 回目と 3 回目の unload では残った。GUI は、malloc の振る舞いに頼らない。

GUI は、`CGBitmapContextCreate` に NULL を渡して、CoreGraphics に bitmap を確保させる ([読み込み](spec.md#読み込み-r103-r104-r109-r1011))。テクスチャの level 0 には、`CGBitmapContextGetData` の画素を入れる。bitmap は、テクスチャを作った後に手放す。

前と後を、issue #140 と同じテストで比べた。

- 2026-12-07 に、Apple M2 Pro、macOS 27.0.1 で測った。nvim は使わない。
- テストは、`crates/app` の `Images` と `image::spawn` で画像を読み、unload する。プロセスの phys_footprint は、`proc_pid_rusage` の `ri_phys_footprint` で読む。各段階の前に 1 秒待つ。テストはコミットしていない。
- `cargo test` の debug ビルドである。前と後の実行ファイルを、交互に 3 回ずつ動かした。load average は 1.4〜5.5 だった。
- 画像は `magick` で作った。1 つ目の条件では、16384 × 16384 の単色の PNG、5712 × 4284 の JPEG、3024 × 1964 の PNG を、この順に 3 回ずつ読んだ。
- 2 つ目の条件では、3817 × 2913 から 4140 × 3160 まで、大きさが少しずつ違う JPEG を 20 枚、1 回ずつ読んだ。

| 測ったもの | 前 | 後 |
|---|---:|---:|
| 16384 × 16384 の PNG を持つ間。テクスチャは 1,376 MiB | 2,409〜2,412 MiB | 1,384〜1,387 MiB |
| 16384 × 16384 の PNG を unload した後 | 1,032〜1,035 MiB | 8〜10 MiB |
| 1 つ目の条件の最後の unload の後 | 1,152〜1,153 MiB | 12 MiB |
| 20 枚の JPEG で、unload した後の最大 | 487〜617 MiB | 10 MiB |

- 前は、unload の後に、読んだ画像の `幅 × 高さ × 4` バイトが残った。16384 × 16384 では 1,024 MiB である。
- 前は、画像を持つ間も、手放した `Vec` の分が残っていた。後は、持つ間も約 1 GiB 少ない。
- 後も、読むたびに少しずつ増えた。20 枚の JPEG では、unload の後の値が 7 MiB から 10 MiB になった。

本物の GUI でも、前と後を 1 回ずつ比べた。

- GUI は、AppKit テストと同じく `run_inactive` で起動した。release ビルドである。nvim は 0.12.7 で、`--clean -n -i NONE` で起動した。
- nvim の Lua が、`neovim_gui_image_load` と `neovim_gui_image_unload` を送った。返事の 1 秒後と、unload の 1 秒後に、GUI のプロセスの phys_footprint を読んだ。
- 画像は上と同じである。JPEG は、20 枚を 3 回ずつ、合わせて 60 回読んだ。
- load average は 1.5〜2.5 だった。動かすためのコードはコミットしていない。

| 測ったもの | 前 | 後 |
|---|---:|---:|
| 最初の load の前 | 36 MiB | 36 MiB |
| 16384 × 16384 の PNG を unload した後 | 1,063〜1,065 MiB | 38〜40 MiB |
| 1 つ目の条件の最後の unload の後 | 1,182 MiB | 41 MiB |
| 60 回の JPEG で、unload した後の最大 | 507 MiB | 39 MiB |

- 後は、60 回の JPEG の間、unload の後の値は 37〜39 MiB だった。増え続けはしなかった。

CoreGraphics のヘッダは、NULL を渡すと、context が bitmap を確保し、context と一緒に解放すると書いている。0 で埋めるとは書いていない。swift のスクリプトで確かめた。

- 2026-12-07 に、同じ Mac で、1 回である。
- 1 × 1 から 5712 × 4284 までの 8 つの大きさで、1 行のバイト数を自動と `幅 × 4` の 2 通りにした。
- 各 5 回、同じ大きさの malloc のブロックと bitmap を汚して手放してから、bitmap を作った。
- 80 回とも、bitmap は 0 で埋まっていた。
- `幅 × 4` を渡すと、CoreGraphics はその値を使った。自動では、1 × 1 から 7 × 5 では 32 バイト、300 × 20 では 1,216 バイトになった。

GUI は、0 で埋まっていることに頼らず、画像を copy の blend mode で描く。画像は bitmap の全体を覆うので、どの画素も画像の画素になる。`crates/app/src/image.rs` の `pixels_are_premultiplied_bgra_in_srgb` は、半透明の画素が前と同じバイトになることを確かめる。

文字の形も、`crates/app/src/font.rs` の `draw` で Rust の配列に描く。こちらは変えない。形は空の atlas に入る大きさまでなので ([atlas](spec.md#atlas))、1 つの配列は最大 16 MiB である。

## D64 GUI のビルドは、client info の version で nvim に知らせる

使う人は、動いている GUI がどのビルドかを、nvim の中で知りたい。ビルドを見分ける値は、nvim の子プロセスには渡したくない。

GUI は、`.app` を作ったコミットを、`nvim_set_client_info` の `version` の `commit` に入れる ([GUI のビルド](spec.md#gui-のビルド-r110))。

- `version` は、nvim がクライアントの版のために持つ引数である。nvim 0.12.7 の `:help nvim_set_client_info` は、`commit` を、コミットのハッシュか、それに似た識別子と書いている。
- GUI は、`SetClientInfo` を最初の要求としてすでに送っている。`version` を埋めるだけで、要求は増えない。
- 同じコミットを、`.app` の `Info.plist` の `CFBundleShortVersionString` にも入れる。Finder の「情報を見る」に出る。
- 版の番号ではなくコミットにするのは、版の番号ではビルドを見分けられないからである。`crates/app/Cargo.toml` と `crates/core/Cargo.toml` の `version` は、ファイルを作ったコミットから 34f193e まで、`0.1.0` のまま変わっていない。`git log -L` で確かめた。34f193e の時点で、リポジトリにタグはない。
- タグを作れば、`git describe` は `v0.1.0-3-g34f193e` の形で、タグとコミットの両方を示す。

nvim が `version` をどう持つかを、プローブで確かめた。

- 2026-12-08 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、nvim 0.12.7 で確かめた。nvim は `--embed --clean -n -i NONE --headless` で起動した。
- `version` が `{commit = "abc1234-dirty"}` の `nvim_set_client_info` を送ると、`nvim_get_chan_info` の `client.version` は `{commit = "abc1234-dirty", major = 0}` だった。
- `version` が `{}` なら、`client.version` は `{major = 0}` だった。`:help nvim_set_client_info` は、`major` を省くと 0 になると書いている。
- 3 回動かし、3 回とも同じだった。
- プローブのスクリプトは一時的なもので、コミットしていない。

次の案は採らなかった。

- About のメニュー項目に出す。About の項目にはメインメニューが要る。[philosophy.md のやらないこと](philosophy.md#やらないこと) は、メニューを作らないと決めている。
- 環境変数で nvim に渡す。環境変数は、nvim のすべての子プロセスに渡る。`:terminal` の shell、LSP のサーバー、ビルドのツールも受け取る。使う人は、nvim の中からだけ見たい。
- GUI が RPC で `g:` の変数を設定する。要求が 1 つ増える。`g:` の名前は、使う人の設定が上書きできる。

## D65 変換中の文節は、IME が選んだ範囲を反転して描く

GitHub issue #145 で、変換中の文節を強調したいという要望があった。sokki が連文節変換をするようになった。GUI は preedit のどの文字にも同じ下線を引くので、どの文節を変換しているかが見えない。

IME がビューに何を渡すかを、プローブで確かめた。

- 2026-12-10 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で確かめた。IME は sokki d6a7e16 である。nvim は使っていない。
- プローブは、`NSTextInputClient` を実装したビューを 1 つ持つアプリである。`validAttributesForMarkedText` は、GUI と同じく空の配列を返す。
- キーは CGEvent で作り、`CGEvent.postToPid` でプローブにだけ送った。かなモードで `Watashinonamae` を打ち、スペースで変換し、`→` で次の文節に移った。
- 2 回動かした。2 回目は続けて、スペースで候補を変え、`←` で前の文節に戻り、Enter で確定した。1 回目と 2 回目で同じ操作の記録は、同じだった。
- 読みが「わたすうい」になったのは、使う人のかなテーブルによる。
- プローブは一時的なもので、コミットしていない。

| 操作 | `setMarkedText` の文字列 | selected |
|---|---|---|
| `Watashinonamae` を打ち終える | `▽わたすういのなまえ` | `{10, 0}` |
| スペースで変換する | `▼ワタ数位の名前` | `{1, 2}` |
| `→` で次の文節に移る | `▼ワタ数位の名前` | `{3, 3}` |
| スペースで候補を変える | `▼ワタ数いの名前` | `{3, 3}` |
| `←` で前の文節に戻る | `▼ワタ数いの名前` | `{1, 2}` |

- 変換中の範囲は、変換中の文節の全体である。文節を移ると、範囲も移る。
- 打っている途中の範囲は、長さが 0 で、位置は打った文字の後ろである。
- macSKK 2.18.3 も、変換の後は語の全体を範囲にする ([D23](#d23-preedit-のカーソルは選んだ範囲の終わりに置く))。

ビューに届いた範囲は、sokki が渡した範囲と違う。

- sokki d6a7e16 の `macos/Sources/SokkiKit/MarkedText.swift` は、いつも長さ 0 の範囲をキャレットとして渡す。変換中のキャレットは、変換中の文節の終わりにある。
- sokki は、文節ごとの属性を `IMKInputController.mark(forStyle:at:)` で作る。プローブからこのメソッドを直接呼ぶと、`kTSMHiliteRawText` には `NSUnderline` がなかった。`kTSMHiliteConvertedText` は 1、`kTSMHiliteSelectedConvertedText` は 2 だった。どれにも `NSMarkedClauseSegment` が付いた。
- ビューに届いた属性は違った。▽ の間は全体が `NSUnderline` 2 で、変換中の `▼` は 1 だった。`NSMarkedClauseSegment` は届かなかった。
- sokki とビューの間で、システムが範囲と属性を書き換えている。書き換えの規則は確かめていない。

GUI は、`setMarkedText` の `selected` を、IME が選んだ範囲として使う。範囲の文字は、前景色と背景色を入れ替えて描く ([preedit](spec.md#preedit-r43-r48-r49))。

- 範囲は `setMarkedText` の引数で届くので、GUI は属性を読まない。
- 反転は、`sokki repl` が変換中の文節に使う描き方である。`crates/sokki-cli/src/input_cmd.rs` は、変換中の文節に下線と反転を付ける。
- 範囲が 1 つ以上のセルを覆うときは、preedit のカーソルを描かない。D23 のとおり範囲の右隣にカーソルを描くと、terminal の `Block` は次の文節の最初の文字を覆う。反転した文節が 1 文字長く見える。insert の縦棒のカーソルは、反転した文節の右端に重なる。
- 長さが 0 の範囲では、今までどおり、その位置にカーソルを描く。
- issue #145 は、insert と terminal で扱いが違いそうだと書いていた。どちらのモードでも、preedit は GUI が描く。違うのはカーソルの形だけである。範囲を覆うときはカーソルを描かないので、2 つのモードは同じに見える。
- 候補ウィンドウの位置 (R3.9) は変えない。

sokki も、システムの書き換えに頼らず、変換中の文節を自分で範囲として渡すように変える ([sokki PR #27](https://github.com/gitusp/sokki/pull/27))。

次の案は採らなかった。

- 属性の `NSUnderline` が 2 の文字を強調する。▽ の間も全体が 2 なので、▽ の全体が強調される。
- 変換中の文節の下線を太くする。下線は細いので、太さの違いは反転より見分けにくいと判断した。

## D66 float がカーソルを覆うときの `replace` も、届いたモード名のとおりに扱う

コードの監査で、insert と terminal の間にも `mode_change` の `replace` が届くと指摘された。カーソルが float に覆われると、nvim はモード名を `replace` に替える。GUI はモード名で経路を決めるので ([ルート表](spec.md#ルート表-r31-r32-r310-r314))、その間のキーは生で届き、preedit は破棄される。

nvim のソースで確かめた。

- nvim 0.13.0 の `src/nvim/ui.c` の 601〜610 行は、`flush` を送る前に、カーソルが覆われているかを調べる。覆われていれば、本当のモードの代わりに `SHAPE_IDX_R` を `mode_change` で送る。`src/nvim/cursor_shape.c` の `shape_table` で、この要素の名前は `replace` である。
- 覆われているかは、711〜728 行の `ui_cursor_is_behind_floatwin` が決める。cmdline の間は、覆われていないとする。カーソルのセルの一番上の grid が、今のウィンドウの grid でも `default_grid` でもなく、その `zindex` が今のウィンドウの `zindex` より 50 以上大きければ、覆われているとする。
- この関数は、grid を重ねる compositor が動くときだけ働く。`ui_attach_impl` は、`ext_multigrid` を使わない UI が attach すると compositor を動かす。GUI は `ext_multigrid` を使わないので、いつも働く。
- 覆われたときにモードを替える振る舞いは、[Neovim PR #37624](https://github.com/neovim/neovim/pull/37624) が入れた。2026-02-04 に merge され、0.12.0 から入っている。カーソルが float に隠れて見えにくいので、下線の形で示すためである。
- 50 の差の条件は、[Neovim PR #39054](https://github.com/neovim/neovim/pull/39054) が足した。2026-04-14 に merge され、0.13.0 に入った。0.12.7 の `ui.c` の 699〜713 行は、`zindex` を比べない。
- `:help ui-mode-change` は、一時的な状態を別のモードとして送ることがあると書いている。

2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、nvim 0.13.0 (Homebrew) で測った。

- nvim は、`tools/golden/golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、GUI と同じ引数で、40x8 で attach した。
- float は、`nvim_open_win` で `relative = 'cursor'`、幅 6、高さ 1 で開いた。focus は移さない。
- ui2 は、`--cmd` で `require('vim._core.ui2').enable({})` を実行して有効にした。カーソルは、30 行のバッファの最後の行に置いた。画面の 6 行目で、`cmdheight=0` では 7 行目である。terminal では、`seq 1 30` の後に `cat` を動かし、カーソルを 6 行目に置いた。
- 各条件 10 回である。表は、float を開くかメッセージを出した後に、`replace` が届いた回数である。
- 測るスクリプトは一時的なもので、コミットしていない。

| 条件 | `replace` が届いた回数 |
|---|---|
| insert で、既定の `zindex` の float がカーソルを覆う | 10 回中 10 回 |
| 同じで、float が `focusable` | 10 回中 10 回 |
| insert で、`zindex` 49 の float がカーソルを覆う | 10 回中 0 回 |
| insert で、`zindex` 50 の float がカーソルを覆う | 10 回中 10 回 |
| 今のウィンドウが `zindex` 50 の float で、`zindex` 99 の float がカーソルを覆う | 10 回中 0 回 |
| 今のウィンドウが `zindex` 50 の float で、`zindex` 100 の float がカーソルを覆う | 10 回中 10 回 |
| terminal で、既定の `zindex` の float がカーソルを覆う | 10 回中 10 回 |
| terminal で、`zindex` 49 の float がカーソルを覆う | 10 回中 0 回 |
| insert で、float がカーソルの 1 行下にある | 10 回中 0 回 |
| insert で、`<C-n>` の補完メニューを出す | 10 回中 0 回 |
| ui2 の insert で、3 行の `nvim_echo` | 10 回中 10 回 |
| ui2 の insert で、4 行の `vim.notify` | 10 回中 10 回 |
| ui2 の insert で、1 行の `nvim_echo` | 10 回中 0 回 |
| ui2 の terminal で、3 行の `nvim_echo` | 10 回中 10 回 |
| ui2 の insert、`cmdheight=0` で、1 行の `nvim_echo` | 10 回中 0 回 |
| ui2 の insert、`cmdheight=0` で、3 行の `nvim_echo` | 10 回中 10 回 |

- 届いた `replace` の `mode_idx` は、どれも 3 だった。normal で `R` を押して入った本当の Replace モードも、`replace` と 3 だった (10 回)。
- 覆われている間も、`nvim_get_mode()` は `i` か `t` を返した。
- insert で float が覆っている間に `x` を打っても、`mode_change` は届かなかった。float を閉じると、`insert` か `terminal` が届いた。ui2 のメッセージでは、次のキーで `insert` か `terminal` が届いた。
- 補完メニューも `zindex` 100 の float だが、カーソルの下の行に出るので、カーソルを覆わない。
- ui2 の 1 行のメッセージは、`cmdheight=1` では cmdline の行に、`cmdheight=0` ではステータス行に出た。どちらも、カーソルの行は覆わなかった。
- ui2 で、カーソルが画面の 1 行目にあると、3 行のメッセージを出しただけでは届かなかった。次に `x` を打つと、`replace` と `insert` が、別々の `flush` で続けて届いた (10 回中 10 回)。1 回だけ画面を記録した。`replace` の `flush` の画面では、カーソルを覆うものは見えなかった。カーソルが 2 行目なら、`x` の後に `replace` は届かなかった (3 回)。原因は確かめていない。
- 監査では、nvim 0.12.7 で、`zindex` 49 の float でも 3 回中 3 回 `replace` が届いた。同じ日に、同じ Mac と同じ起動の引数で、40x10 と 40x8 で測った。

GUI の側は、`crates/core` の `Input` で確かめた。

- insert で preedit `k` を持った後に `set_mode("replace")` を呼ぶと、`DiscardMarkedText` と `ClearPreeditAtFlush` が返った。その後の `a` は、IME を通さずに `a` として送られた。`set_mode("insert")` の後の `a` は、IME に通された。terminal でも同じだった。
- 2 回動かし、2 回とも同じだった。動かすためのコードはコミットしていない。
- 本物の IME と、通知を出すプラグインでは試していない。日本語を打っている間に、通知や LSP の進み具合の float がカーソルに重なると、打った文字が変換されずに入り、preedit が消えるはずである。

GUI は、この `replace` を直さない ([ルート表](spec.md#ルート表-r31-r32-r310-r314))。

- GUI が受け取る redraw では、覆われたときの `replace` と本当の Replace モードの `replace` は、モード名も `mode_idx` も同じである。
- 見分けるには、float がどこにあるかを知る必要がある。GUI は `ext_multigrid` を使わず、float を重ねた後の grid を受け取るので、float の位置を知らない。
- 直前のモードからも推し量れない。insert で `<Insert>` を押すと、本当の Replace モードに入り、`replace` と 3 が届く。`nvim_get_mode()` は `R` を返した (10 回)。
- float の位置や本当のモードを、フックや要求で nvim に問い合わせる案は採らない。`nvim_get_mode()` の返事は `mode_change` より後に届くので、それまでのキーの経路と preedit の扱いに、別の規則が要る。issue #147 では、nvim が送らない情報を GUI の仕組みで補うと、文書化された 1 つの制限が、見つけにくい複数の制限に変わった (PR #151、#152)。
- ソースでは、`ext_multigrid` を使う GUI だけが attach していれば、compositor は動かず、この `replace` も届かない。その代わり、GUI が float を重ねて描くことになる。[philosophy.md のやらないこと](philosophy.md#やらないこと) は、`ext_multigrid` を使わないと決めている。
- `replace` を IME の経路にする案も採らない。`r` の後の 1 文字と、本当の Replace モードのキーが、IME に渡る。

上流で直す案は、モード名を本当のモードのままにし、覆われたことを `mode_idx` だけで示すことである。`:help ui-mode-change` と `mode_info_set` の説明は、カーソルの形を `mode_idx` で決めるように書いている。GUI もカーソルの形を `mode_idx` で決めるので、この案なら GUI は変えずに済む。上流には、まだ issue を出していない。[philosophy.md の原則](philosophy.md#原則) の 5 に合わせ、実際に困る場面に出会ったら、検討し直す。

## D67 ドロップしたファイルは、別の User autocmd で nvim に渡す

GitHub issue #158 である。Claude Code に画像のファイルをドロップできると便利だった、と書かれている。terminal は、ウィンドウにドロップしたファイルのパスを貼る。GUI は、ウィンドウへのドロップを扱っていなかった。

GUI は、ドロップしたファイルのパスを、User autocmd `NeovimGuiDrop` の `data.paths` に入れて nvim に渡す。ファイルを開くか、パスを貼るかは、init.lua で決める。[D42](#d42-finder-と-dock-から開くファイルは-user-autocmd-で-nvim-に渡す) と同じく、[philosophy.md の原則](philosophy.md#原則) の 1 と 2 に合わせる。

### terminal モードで貼る

issue の場面は、init.lua の autocmd だけで作れる。2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で確かめた。`python3 tools/measure.py drop` で測り直せる。

- nvim は、`golden.py` の `Nvim` で、`--embed --clean -n -i NONE` と `-u` の init.lua で起動し、80x24 で attach した。
- init.lua の `NeovimGuiDrop` の autocmd は、terminal モードなら、`shellescape` で囲んだパスを空白でつなぎ、`nvim_paste` で貼る。
- `:terminal` のジョブは、Python のスクリプトである。bracketed paste を有効にし、読んだバイト列をすべてファイルに書く。
- パスは、空白を含む `Screenshot 2026-12-11 at 10.00.00.png` と、`'` を含む `it's here.png` の 2 つである。
- `i` で terminal モードに入り、`nvim_exec_autocmds` を `nvim_exec_lua` で送った。`open.lua` が `VimEnter` の後に実行するのと同じ呼び出しである。10 回測った。
- 10 回とも、ジョブは、`ESC [200~` と `ESC [201~` で囲んだ 2 つのパスを読んだ。パスの `'` は `'\''` になった。ほかのバイトはなかった。
- モードは、10 回とも、送る前も後も `t` だった。

issue の場面そのものも、2026-12-12 に確かめた。

- ジョブを、Claude Code 2.1.345 に替えた。Claude Code は、このリポジトリで起動した。
- パスは、上と同じ名前の 1x1 の PNG である。init.lua と nvim の起動のしかたは、上と同じである。
- 3 回とも、Claude Code の入力欄は `[Image #1] [Image #2]` になった。Claude Code は、`shellescape` で囲んだパスを、2 つの画像として読んだ。
- メッセージは送らず、Ctrl-C で Claude Code を終えた。
- この確認は、Claude Code とそのログインが要るので、`measure.py` に入れていない。

### Finder から開くファイルと分ける

ドロップしたファイルも、Finder から開くファイルと同じ `NeovimGuiOpen` で渡す案を考えた。nvim との約束は増えず、今ある autocmd がそのまま動く。この案は採らない。

- 同じ autocmd では、init.lua は、Finder から開いたファイルか、ドロップしたファイルかを見分けられない。
- terminal モードでパスを貼る autocmd は、Finder の「このアプリケーションで開く」で選んだファイルも貼ってしまう。Finder で選ぶのは、ファイルを開く操作である。

### GUI はパスを貼らない

GUI が、terminal と同じく、パスを文字列にして `nvim_paste` で貼る案も考えた。この案も採らない。

- パスの囲み方は、貼る先で変わる。shell には、`shellescape` で囲んだパスが要る。Vim のバッファには、囲まないパスが要る。
- GUI は、囲み方の設定を持てない。GUI 用の設定ファイルは作らない ([philosophy.md の原則](philosophy.md#原則) の 2)。
- パスを配列のまま渡せば、init.lua が囲み方を選べる。

### 前面に出す

GUI は、ドロップを受け付けたら、`NSApplication` の `activate` でアプリを前面に出す。issue の場面では、画像のパスを貼った後に、Claude Code への指示を打つ。GUI が前面に出なければ、キーを打つ前に、GUI のウィンドウをクリックすることになる。

- ドロップの後に、ドラッグの元のアプリが前面に残るかは、まだ実機で確かめていない。
- `activate` で GUI が前面に出るかも、まだ確かめていない。
- どちらも、[testing.md の手動で確認すること](testing.md#手動で確認すること) に入れた。前面に出なければ、R8.7 を作る前に、この判断を見直す。

### ドラッグの間に返す値

ビューは、`draggingEntered:` だけで、受け付けるかどうかを返す。`draggingUpdated:` は持たない。

- macOS 27.0 の SDK の `NSDragging.h` は、`draggingUpdated:` の宣言に、受け先が `draggingEntered:` に応えて `draggingUpdated:` に応えなければ、`draggingEntered:` の戻り値を使うと書いている。
- `draggingUpdated:` が要るのは、ビューの中の位置で返す値を変える受け先である。GUI は、ドロップの位置を使わない。

### ドロップの位置

GUI は、ドロップの位置を渡さない。issue の場面では、`:terminal` のウィンドウにカーソルがある。分割したウィンドウのどれに落としたかを、init.lua が知りたい場面が出てきたら、`data` に位置を足す。足しても、`data.paths` だけを読む autocmd は動き続ける。

### ファイルの URL を持たないドラッグ

GUI は、ファイルの URL を持たないドラッグを受け付けない。ドラッグには、ファイルの URL の代わりに、ファイルの約束 (`NSFilePromiseReceiver`) を持つものがある。ファイルの約束を受け取るには、GUI がファイルを書くディレクトリを決めることになる。そのディレクトリを決める nvim のオプションはない。

- どのアプリのドラッグがファイルの約束になるかは、まだ確かめていない。
- macOS のスクリーンショットのサムネイルのドラッグが、ファイルの URL を持つかも、まだ確かめていない。issue の場面に近いので、[testing.md の手動で確認すること](testing.md#手動で確認すること) に入れた。

ビューは、ドラッグがファイルの URL を持つかを、`draggingEntered:` では調べない。調べるのは AppKit である。

- Apple の Drag and Drop Programming Topics の「Dragging Destinations」は、受け先が `NSDraggingDestination` のメッセージを受け取るのは、ドラッグの pasteboard のデータの型に合う型を登録しているときだけだと書いている。ビューが登録する型は、`NSPasteboardTypeFileURL` だけである。
- 2026-12-12 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1 で、`pasteboardWithUniqueName` の pasteboard に 10 通りの中身を書いて確かめた。pasteboard の `types` が `public.file-url` を含むかと、[spec.md のドロップ](spec.md#ドロップ-r85r87) の読み方でファイルの URL を読めるかを比べた。各 1 回である。
- 文字列だけ、Web の URL だけ、`file:` の URL の文字列を入れた `public.url` だけ、ファイルの約束の型だけ、`NSFilePromiseProvider` だけの 5 通りは、`public.file-url` を含まず、URL も読めなかった。
- ファイルの URL が 1 つ、ファイルの URL が 2 つ、存在しないファイルの URL、`NSFilenamesPboardType` のパスだけの 4 通りは、`public.file-url` を含み、URL も読めた。
- URL でないバイト列を `public.file-url` の型で書いた 1 通りだけは、`public.file-url` を含むのに、URL を読めなかった。このドラッグでは、ポインタに `+` が付く。`performDragOperation:` は、URL を読めないので、何も送らずに NO を返す。

## D68 マウスは、nvim が mouse_on を送っている間だけ送る

GitHub issue #158 である。題はマウスのサポートで、本文はドロップの場面だった。[philosophy.md](philosophy.md#やらないこと) は、マウスの操作を作らないと決めていた。issue では、ドロップ ([D67](#d67-ドロップしたファイルは別の-user-autocmd-で-nvim-に渡す)) に加えて、クリック、ドラッグ、ホイールも扱うことにした。

GUI は、マウスの操作を `nvim_input_mouse` で送るだけにする。操作の意味は、nvim の `mouse`、`mousescroll`、`mousetime`、`mousemoveevent` と、init.lua のマッピングが決める。GUI は、文字を選ばず、自分でスクロールもしない。[philosophy.md の原則](philosophy.md#原則) の 1 と 2 に合わせる。

### mouse が空でも nvim は動く

2026-12-11 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で確かめた。`python3 tools/measure.py mouse` で測り直せる。

- nvim は、`golden.py` の `Nvim` で `--embed --clean -n -i NONE` で起動し、40x10 で attach した。バッファは 100 行で、N 行目は `line N word other` である。
- 条件ごとに nvim を起動し直し、5 回ずつ測った。どの条件も、5 回とも同じ結果だった。
- 表のカーソルは `nvim_win_get_cursor` の値である。行は 1 から、列は 0 から数える。

| 操作 | `mouse=` | `mouse=a` |
|---|---|---|
| normal で (3, 10) をクリック | カーソルが `[4, 10]` に動いた | 同じ |
| insert で (3, 10) をクリック | カーソルが `[4, 10]` に動いた | 同じ |
| normal で (3, 10) のホイールを下に 2 回 | 画面の先頭が 7 行目になった | 同じ |

- nvim 0.13.0 の `api-ui-events.txt` は、`mouse_on` と `mouse_off` が役に立つ場面を 2 つ挙げている。terminal の UI と、nvim のマウスがほかのマウスの使い方とぶつかるアプリに埋め込む場合である。ほかの UI は無視してよい、と書いている。
- 上の表では、`mouse` が空でも、nvim は `nvim_input_mouse` で動いた。GUI が `mouse_off` を無視すると、init.lua で `mouse` を空にしても、マウスが効いてしまう。
- そのため、GUI は、`mouse_on` が届いている間だけ、マウスの操作を送る。

### ほかの UI も、mouse_off の間は送らない

`mouse` を効かせるのに `mouse_on` と `mouse_off` を使うのは、nvim の TUI と同じ形である。2026-12-12 に、各リポジトリの既定のブランチのソースを読んで確かめた。

- nvim は、`src/nvim/ui.c` の `ui_check_mouse` で、`mouse` と今のモードから、マウスが効くかを決める。
- nvim の TUI は、`mouse_on` で外側の terminal のマウスの報告を有効にし、`mouse_off` で無効にする。`src/nvim/tui/tui.c` の `tui_mouse_on` と `tui_mouse_off` で確かめた。外側の terminal が報告しないので、`mouse` が空なら、クリックは nvim に届かない。
- nvim-qt は、`mouse_off` の間、マウスの操作を扱わない。`src/gui/shell.cpp` の 682 行目から 684 行目と、1525 行目と 1625 行目で確かめた。
- Neovide も、`mouse_off` の間、ボタンとホイールの操作を扱わない。`src/editor/mod.rs` の 290 行目から 297 行目と、`src/window/mouse_manager.rs` の 427 行目と 521 行目で確かめた。
- nvim のヘルプは、ほかの UI はこのイベントを無視してよいと書いている。下の表のとおり、無視すると、`mouse` を空にしてもマウスが効く。

### mouse_on と mouse_off が届くとき

同じ条件で、各手順の後に nvim が送った `mouse_on`、`mouse_off`、`mode_change` を記録した。5 回とも同じだった。

| 手順 | 届いたイベント |
|---|---|
| attach する。`--clean` なので `mouse=nvi` である | `mode_change normal`、`mouse_on` |
| `mouse=` にする | `mouse_off` |
| `mouse=a` にする | `mouse_on` |
| `mouse=n` にする | なし |
| `i` | `mode_change insert`、`mouse_off` |
| `<Esc>` | `mode_change normal`、`mouse_on` |
| `:` | `mode_change cmdline_normal`、`mouse_off` |
| `<Esc>` | `mode_change normal`、`mouse_on` |
| `mouse=nvi` にして、`:terminal cat` を開く | なし |
| `i` | `mode_change terminal` |
| `<C-\><C-n>` | `mode_change normal` |
| `-c 'set mouse='` で起動した nvim に attach する | `mode_change normal`、`mouse_off` |
| その nvim で `mouse=a` にする | `mouse_on` |

terminal モードには、ほかのモードからも入れて確かめた。どれも、新しい nvim で `:terminal cat` を開いてから始めた。5 回とも同じだった。

| `mouse` | 手順 | 届いたイベント |
|---|---|---|
| `nvi` | `:` | `mode_change cmdline_normal`、`mouse_off` |
| `nvi` | `startinsert<CR>` | `mode_change terminal`、`mouse_on` |
| `i` | `i` | `mode_change terminal` だけ。`mouse_off` のまま |
| `c` | `:` | `mode_change cmdline_normal`、`mouse_on` |
| `c` | `startinsert<CR>` | `mode_change terminal`、`mouse_off` |

- nvim は、attach の直後に、その時点の状態を送った。GUI は、どちらかが届くまでは送らない。
- terminal モードは、normal モードと同じく、`mouse` の `n` で決まった。normal モードから入るときは、どちらも届かなかった。
- `mouse` には、terminal モードのフラグがない。`mouse=nvit` は `E539` で拒まれた。これは 1 回確かめた。

### nvim が決めること

同じ条件で、`mouse=a` にして確かめた。各 5 回で、5 回とも同じ結果だった。

- grid の外の (50, 99) をクリックしても、カーソルは動かなかった。そのため、GUI は、grid の外の位置を、いちばん近いセルにして送る。
- (2, 5) で押し、(3, 8) と (4, 12) にドラッグして離すと、Visual モードになり、カーソルは `[5, 12]` に動いた。
- (3, 7) を 2 回クリックすると、Visual モードで `word` を選んだ。3 回クリックすると、行の Visual モードになった。0.6 秒あけた 2 回では、normal モードのままだった。`mousetime` の既定は 500 ms である。nvim がクリックを数えるので、GUI は数えない。
- 修飾キーを `M-C-S-D-` にしたクリックは、`<M-C-S-D-LeftMouse>` のマッピングを動かした。GUI は、キーと同じ順と記法で送る。
- `mousemoveevent` が off でも、`move` は `<MouseMove>` のマッピングを動かした。
- `:help 'mousemoveevent'` は、ポインタの移動が保留中のマッピングを打ち切ることがあると書いている。`mousemoveevent` が off のまま、normal モードに `ab` のマッピングを作って確かめた。`a` と `b` を続けて送ると、マッピングが動いた。`a`、(4, 4) の `move`、`b` の順に送ると、`a` が append として動き、`b` が挿入された。
- そのため、GUI は、`mousemoveevent` が on のときだけ `move` を送る。`mousemoveevent` の値は、`option_set` で届く。

### 拡大の並びの上のクリック

同じ条件で、2 倍の見出し `AB` を置いた。

- 行 0 は `x`、行 2 は見出し、行 3 は `y` である。見出しの 2 つの文字には、extmark の `hl_group` で `NeovimGuiScale200` の印を付けた。
- 各文字の後ろに、`NeovimGuiScalePad` の空白 1 つを、inline の virt_text で置いた。行 2 の列 0 から 3 は、`A`、空き、`B`、空きになる。
- 行 1 は、`virt_lines_above` で空けた予約行である。
- 各セルを `mouse=a` でクリックし、カーソルを読んだ。各 5 回で、5 回とも同じ結果だった。表のカーソルの列は、`A` が 0、`B` が 1、行の終わりが 2 である。

| クリックしたセル | 描いた文字 | normal | insert |
|---|---|---|---|
| (2, 0) | `A` | `[2, 0]` | `[2, 0]` |
| (2, 1)、空き | `A` の右半分 | `[2, 1]` | `[2, 1]` |
| (2, 2) | `B` | `[2, 1]` | `[2, 1]` |
| (2, 3)、空き | `B` の右半分 | `[2, 1]` | `[2, 2]` |
| (1, 0)、予約行 | `A` の上半分 | `[2, 0]` | `[2, 0]` |
| (1, 2)、予約行 | `B` の上半分 | `[2, 0]` | `[2, 0]` |
| (2, 4)、並びの右 | なし | `[2, 1]` | `[2, 2]` |

- `A` の右半分を描く空きセルをクリックすると、nvim はカーソルを `B` に置いた。
- 予約行をクリックすると、nvim は列に関係なく、カーソルを行の先頭の `A` に置いた。
- そのため、GUI は、並びのセルを、ポインタの下に描いた文字のセルにして送る ([spec.md の位置](spec.md#位置-r113))。(2, 1) と (1, 0) は `A` の (2, 0) に、(2, 3) と (1, 2) は `B` の (2, 2) になる。
- insert で `B` の右半分をクリックすると、カーソルは `B` の前に来る。GUI が送るのは `B` のセルだからである。行の終わりに置くには、並びの右をクリックする。

### 送るかどうかを core で決める

押したボタンとホイールの足した値は、`crates/core` の `mouse::Pointer` と `mouse::Scroll` が持つ。`crates/app` が持つと、送るかどうかの規則を、ゴールデンテストで確かめられないからである。

- `Pointer` は、`Press` を送ったボタンについてだけ、`Drag` と `Release` を送る。`mouse_off` が届いた後も、そのボタンを離すまで送る。nvim は、押したボタンを離す操作をいつも受け取る。
- AppKit は、key でないウィンドウのクリックを `mouseDown:` に渡さない。そのクリックの `Release` も、`Press` を送っていないので送らない。
- `Pointer` は、押したボタンがあっても `Move` を送る。Apple の Cocoa Event Handling Guide の「Handling Mouse Events」は、mouse-moved のイベントは mouse-down から次の mouse-up までの間には起こらないと書いている。押したボタンがあるのに `mouseMoved:` が届くのは、そのボタンの `…Up:` が届かなかったときだけである。そこで `Move` を止めると、そのボタンをもう 1 回押して離すまで、`Move` を送れなくなる。
- ホイールの量は、`Ui::mouse` が false の間は `Scroll` に渡さない。`mouse_on` が届いた後に、前の量で余分にスクロールしないためである。

### 同じセルの Drag と Move

GUI は、`Drag` と `Move` を、前の操作と同じセルでも送る。同じセルの `Drag` と `Move` は、nvim が捨てる。[philosophy.md の原則](philosophy.md#原則) の 1 に合わせる。

2026-12-12 に、[mouse が空でも nvim は動く](#mouse-が空でも-nvim-は動く) と同じ条件で確かめた。`python3 tools/measure.py mouse` で測り直せる。

- `mouse=a` と `mousemoveevent` にして、マッピングが動いた回数を数えた。各 5 回で、5 回とも同じ結果だった。
- 右、中、4 番目、5 番目のボタンの `press` は、`<Nop>` に対応付けた。既定では、右ボタンの `press` が nvim のメニューを出すからである。

| 送った操作 | 数えたマッピング | 動いた回数 |
|---|---|---|
| (3, 5) で左ボタンの `press`、(3, 5) の `drag` を 3 回 | `<LeftDrag>` | 0 |
| (3, 5) で左ボタンの `press`、(3, 6)、(3, 6)、(3, 7) の `drag` | `<LeftDrag>` | 2 |
| (4, 4) の `move` を 3 回 | `<MouseMove>` | 1 |
| (4, 4)、(4, 5)、(4, 4) の `move` | `<MouseMove>` | 3 |
| (4, 4) のクリック、(4, 4) の `move` | `<MouseMove>` | 0 |
| (4, 4) の `wheel` の `down`、(4, 4) の `move` | `<MouseMove>` | 1 |
| 右、中、4 番目、5 番目のボタンのそれぞれで、(3, 5) で `press`、(3, 5)、(3, 5)、(3, 6) の `drag` | `<RightDrag>`、`<MiddleDrag>`、`<X1Drag>`、`<X2Drag>` | どれも 1 |

- nvim は、前の `press`、`drag`、`release`、`move` と同じセルの `drag` と `move` を捨てた。`wheel` のセルは、前のセルにならなかった。
- 捨てた操作は、保留中のマッピングを打ち切らなかった。normal モードに `ab` のマッピングを作り、(4, 4) の `move`、`a`、(4, 4) の `move`、`b` の順に送ると、マッピングが動いた。2 つ目の `move` を (4, 5) にすると、`a` が append として動いた。(4, 4) のクリック、`a`、(4, 4) の `drag`、`b` の順でも、マッピングが動いた。どれも各 5 回で、5 回とも同じ結果だった。
- nvim 0.13.0 のソースでは、`src/nvim/os/input.c` の `check_multiclick` が捨てる。362 行目から 369 行目で、ドラッグの操作のセルが前のセルと同じなら、`skip_event` を true にする。`src/nvim/keycodes.c` の 162 行目の表では、`<MouseMove>` もドラッグの操作である。
- 同じ関数は、358 行目から 360 行目で、ホイールの操作を、前のセルを書き換える前に抜ける。
- `nvim_input_mouse` は、`input_enqueue_mouse` から `check_multiclick` を呼ぶ。`skip_event` が true なら、入力に何も足さない。
- 前の `Pointer` は、送った `Press`、`Drag`、`Release`、`Move` のセルを覚え、同じセルの `Drag` と `Move` を送らなかった。GUI が送らなかった操作は、どれも nvim が捨てる操作である。そのため、`Pointer` は最後に送ったセルを覚えない。
- GUI が送る要求は増える。`Drag` は `…Dragged:` のたびに、`Move` は `mouseMoved:` のたびに送る。

### ホイールの換算

ホイールの量の換算は、まだ実機で確かめていない。[testing.md の手動で確認すること](testing.md#手動で確認すること) に入れた。次の考えで決めた。

- マウスのホイールの量は、行の数である。GUI は、1 回の `scrollWheel:` で 1 回以上送る。ホイールを 1 目盛り回せば、必ずスクロールする。
- トラックパッドの量は、ポイント数である。GUI は、量を足していき、セル 1 つ分ごとに 1 回送る。
- 1 回でスクロールする行の数は、`mousescroll` で決める。GUI は、量に掛ける倍率を持たない。
- 絶対値の大きい軸だけを使う。縦に動かす指が少し横にずれても、`nowrap` のバッファが横にスクロールしないようにするためである。
- 使わなかった軸の足した値は、捨てずに残す。縦と横を交互に大きく動かしても、それぞれの軸の量は失われない。
- マウスのホイールの量は、トラックパッドの足した値を変えない。2 つの機器を同時に使うことは考えない。
- Shift を押したホイールも、届いた量のとおりに送る。macOS が縦の量を横の量にして届けるかは、確かめていない。
- 実機では、向きがナチュラルスクロールの設定に合うかと、マウスのホイールの 1 目盛りの量を確かめる。

### 大きさを送り直す回数

[D30](#d30-nvim-が自分で変えた大きさはウィンドウの大きさで戻す) の送り直す回数は、人の操作のたびに 0 に戻す。`Mouse` と `Drop` も人の操作なので、`Input` と同じく 0 に戻す ([spec.md の nvim が変えた大きさを戻す](spec.md#nvim-が変えた大きさを戻す-r65))。

- マウスで選んだバッファや、ドロップで開いたファイルの modeline が大きさを変えても、GUI は送り直す。
- `Move` も 0 に戻す。`Move` は、`mousemoveevent` が on のときに、`mouseMoved:` のたびに送る。`Drag` も、`…Dragged:` のたびに送る。
- GUI は、nvim が捨てる同じセルの `Drag` と `Move` でも、0 に戻す ([同じセルの Drag と Move](#同じセルの-drag-と-move))。前は、セルが変わったときだけ 0 に戻した。
- `VimResized` の autocmd との送り合いは、ポインタが動いている間だけ続く。ポインタが止まれば、送り合いも止まる。

### リンクを開く

マウスの操作を送れば、リンクは nvim だけで開ける。2026-12-12 に、Apple M2 Pro (Mac14,12)、macOS 27.0.1、Homebrew の nvim 0.13.0 で確かめた。`python3 tools/measure.py link` で測り直せる。

- nvim は、`golden.py` の `Nvim` で、`--embed --clean -n -i NONE` で起動し、80x24 で attach した。
- `vim.ui.open` を、渡された URL を覚えるだけの関数に置き換えた。ブラウザは開かない。
- Markdown のバッファでは、`vim.treesitter.start` で treesitter を動かした。
- Cmd+クリックは、normal モードで `<D-LeftMouse>` を `<LeftMouse>gx` に、terminal モードで `<C-\><C-n><LeftMouse>gx` につないだ。どちらも `remap` を付けた。
- 右クリックの後、nvim が描いたメニューに「Open in web browser」があれば、`<Down>` と `<CR>` で選んだ。なければ `<Esc>` を送った。
- 各 5 回で、5 回とも同じ結果だった。

| 操作 | クリックした文字 | `vim.ui.open` に渡った値 |
|---|---|---|
| Cmd+クリック | Markdown の `[docs](https://neovim.io/doc/)` の `docs` | `https://neovim.io/doc/` |
| Cmd を押さないクリック | 同じ `docs` | なし |
| Cmd+クリック | テキストのバッファの `https://example.com/a?b=1` | `https://example.com/a?b=1` |
| Cmd+クリック | `:terminal` のバッファの URL。normal モードと terminal モードの両方 | その URL。どちらも、後のモードは `nt` だった |
| Cmd+クリック | `:terminal` のバッファの OSC 8 のリンク `osc8link` | `osc8link`。リンク先の URL ではない |
| 右クリックのメニュー | Markdown の `docs`、テキストの URL、`:terminal` の URL | それぞれの URL |
| 右クリック | URL でない `see` | メニューに項目が出ず、なし |

- GUI は、リンクを開く仕組みを持たない。開き方は、nvim の既定のメニューと init.lua のマッピングが決める。
- `:terminal` の OSC 8 のリンクは、この方法では開けない。nvim は、OSC 8 の URL を、`hl_attr_define` の `url` で UI に送る。開き方は、[D69](#d69-osc-8-のリンクはinitlua-が-gui-に-url-を尋ねて開く) で決めた。

### 採らなかった案

- `mouse_on` と `mouse_off` を無視して、いつも送る。上の表のとおり、`mouse` を空にしてもマウスが効いてしまう。
- GUI がクリックの回数を数え、`<2-LeftMouse>` を `nvim_input` で送る。nvim が `mousetime` で数えるので、要らない。
- Shift を押した操作を送らず、GUI が文字を選ぶ。選んだ文字をコピーする仕組みも要る。nvim の Visual モードで足りる。

## D69 OSC 8 のリンクは、init.lua が GUI に URL を尋ねて開く

issue #158 で、`:terminal` の OSC 8 のリンクもクリックで開きたいと求められた。[D68](#リンクを開く) のとおり、`gx` は OSC 8 のリンク先を開けない。nvim は、リンク先を `hl_attr_define` の `url` で UI に送る。nvim 0.13.0 のヘルプには、`:terminal` のリンク先を Lua から読む方法が書かれていない。

### Claude Code は nvim の中でも OSC 8 を出す

2026-12-12 に、Claude Code 2.1.345 を nvim 0.13.0 の `:terminal` で起動し、8 秒の間に届いた `hl_attr_define` を見た。nvim は `--embed --clean -n -i NONE` で起動し、80x24 で attach した。

- Claude Code の下の欄の `PR #159` の hl は、`url` に PR の URL を持っていた。
- 環境変数 `FORCE_HYPERLINK=1` を付けても付けなくても、同じだった。各 1 回確かめた。

### GUI は、尋ねられた URL を返すだけにする

- GUI は、`url` を hl の表に覚える。nvim から `neovim_gui_url` の要求が届いたら、そのセルの `url` を返す。
- いつ尋ね、返った URL をどうするかは、init.lua が決める。
- GUI はすでに、nvim から届いた要求に、届いた順に返事をしている ([D33](#d33-gui-のチャンネルの種類は-msgpack-rpc-にする))。この判断で変わるのは返事の中身だけで、返事の順は変わらない。
- GUI は、届いた順にメッセージを扱う。nvim の要求は、それより前に nvim が送った redraw の後に届く。そのため、GUI の答えには、nvim が要求の前に送った grid がすべて入る。

### 尋ねる形を試す

[spec.md のリンク](spec.md#リンク-r119) の init.lua で試した。`vim.ui.open` だけを、渡された URL を覚える関数に置き換えた。`python3 tools/measure.py link` の後半で測り直せる。

- `measure.py` が GUI の代わりをした。`hl_attr_define` の `url` と、`grid_line` のセルの hl を覚え、`neovim_gui_url` に答えた。
- nvim は `--embed --clean -n -i NONE` で起動し、80x24 で attach した。測った日と Mac は [D68](#リンクを開く) と同じである。
- `:terminal` の `printf` は、`go `、リンク先が `https://example.com/osc` の `osc8link`、` back `、`https://example.com/t` を 1 行に出した。
- 各 5 回で、5 回とも同じ結果だった。

| Cmd+クリックした文字 | 前のモード | GUI の返事 | 後のモード | `vim.ui.open` に渡った値 |
|---|---|---|---|---|
| `osc8link` | `t` | `https://example.com/osc` | `t` | `https://example.com/osc` |
| `osc8link` | `nt` | `https://example.com/osc` | `nt` | `https://example.com/osc` |
| `back` | `t` | nil | `nt` | `back`。`gx` がファイル名として開こうとした |
| `https://example.com/t` | `t` と `nt` | nil | `nt` | `https://example.com/t` |
| Markdown の `[docs](https://neovim.io/doc/)` の `docs` | `n` | `https://neovim.io/doc/` | `n` | `https://neovim.io/doc/` |
| テキストのバッファの `https://example.com/a?b=1` | `n` | nil | `n` | `https://example.com/a?b=1` |

- terminal モードのまま開けたのは、GUI の返事で開いたときだけだった。
- treesitter の `url` も `hl_attr_define` の `url` で届くので、Markdown のリンクも GUI の返事で開いた。
- 例の初めの版は、`gx` に回すかを、モードが `n` かどうかで決めていた。`:terminal` のバッファの normal モードは `nt` なので、ただの URL を開けなかった。今の例は、モードが `t` かどうかで、`gx` の前に terminal モードを抜けるかを決める。

### golden の link シナリオは、url の hl を先に作る

- `:terminal` が OSC 8 のリンクを出すと、nvim は、リンク先を `url` に持つ hl を新しく作る。
- この hl の `hl_attr_define` は、多くの記録では、`flush` だけを伴う redraw で届いた。いくつかの記録では、リンクの行の `grid_line` と同じ redraw で届いた。
- そのため、`printf` の手順だけのシナリオは、記録し直すとバイト列が変わることがあり、`golden.py check` がときどき失敗した。
- 先に `lua` の手順で、同じリンク先を `url` に持つ extmark を置くと、nvim は、そのときに hl を作る。`printf` の手順では、リンクの文字のセルはその hl を使い、`hl_attr_define` は届かない。

2026-12-12 に、Apple M2 Pro、macOS 27.0.1、nvim 0.13.0 で測った。シナリオを続けて記録し、各回を、その続けた記録の 1 回目と比べた。load average は 1.1 から 2.2 で、別の nvim のテストも同時に動いていた。

| シナリオの形 | 記録した回数 | 1 回目と違った回数 |
|---|---|---|
| `printf` の手順だけ | 300 (100 回と 200 回) | 4 (2 回と 2 回) |
| extmark の手順の後に `printf` | 400 (100 回と 300 回) | 0 |

- 違った 4 回は、どれも `01.msgpack` だけが違った。`url` の hl の `hl_attr_define` が、`grid_line` と同じ redraw で届いていた。

### 採らなかった案

- GUI が、Cmd+クリックで `url` のセルを自分で開く。init.lua は要らない。しかし、クリックの意味を GUI が決めることになる。init.lua で `<D-LeftMouse>` を対応付けても、GUI が先に開いてしまう。
- GUI が、クリックのたびに、そのセルの `url` を User autocmd で nvim に渡す。どのクリックをリンクの操作とするかは、結局 init.lua が決める。尋ねる形なら、要るときだけ渡せばよい。
- nvim が、`:terminal` のリンク先を Lua から読めるようになるのを待つ。いつ変わるかは、この GUI からは決められない。読めるようになれば、`neovim_gui_url` は要らなくなる。

## D70 画像のスレッドは、load ごとに autorelease pool を空にする

2026-12-12 のレビューで、画像のスレッドに autorelease pool がないと指摘された。`thread::spawn` で作ったスレッドには、pool がない。pool がないと、Metal と Foundation が autorelease したオブジェクトは解放されない。

2026-12-12 に、Apple M2 Pro、macOS 27.0.1、rustc 1.95.0 で測った。nvim は使わない。

- `crates/app` の `Images` と `image::spawn` で、2 × 2 ピクセルの PNG の load と unload を繰り返す一時的なテストを足した。テストはコミットしていない。
- 100 回の後と、さらに 5000 回の後に、テストのプロセスの phys_footprint を、`proc_pid_rusage` の `ri_phys_footprint` で読んだ。
- `OBJC_DEBUG_MISSING_POOLS=YES` で、pool のないスレッドで autorelease されたオブジェクトを runtime に書かせた。
- release ビルドで、前と後を 3 回ずつ動かした。測った後に 2 回見た load average は、1.81 と 2.72 だった。

| 測ったもの | 前 | 後 |
|---|---:|---:|
| 5000 回で増えた phys_footprint | 2.6〜2.7 MiB | 0.4〜0.5 MiB |
| 1 回の load で、画像のスレッドが pool なしで autorelease したオブジェクト | 3 | 0 |

- 前は、1 回の load ごとに、`MTLTextureDescriptorInternal`、`AGXG14XFamilyBlitContext`、`__NSCFString` を 1 つずつ autorelease した。runtime は、どれも解放されないと書いた。
- 前も後も、1 回の load ごとに `AGXG14SDevice` が 2 つ残った。テストのスレッドがテクスチャを手放すときに autorelease したものである。テストのループも pool で囲むと、5100 回で 1 つになった (1 回)。GUI では、テクスチャを手放すのは main で、main には AppKit の pool がある。
- 後に残った 1 回あたり 0.08〜0.11 KiB の増え方は、調べていない。テストのループも pool で囲んだときも、0.08 KiB だった。
- GUI のプロセスでは測っていない。

画像のスレッドは、1 つの load を `objc2::rc::autoreleasepool` の中で扱う ([スレッド](spec.md#スレッド-r25-r26))。

## D71 予約行は、文字の行の下に置く

拡大の並びの予約行を、文字の行のすぐ上から、すぐ下に移した。約束の版は 2 になる ([約束を知らせる](spec.md#約束を知らせる-r910))。D49 の「予約行は、見出しの上に置く」を置き換える。

D49 が上を選んだ理由は、もう成り立たない。

- D49 では、予約行を下に置くと、補完のメニューが、編集中の見出しの下半分を覆った。
- 後に、markdown-style.nvim は、カーソルの行の見出しを 1 倍で描くことにした (markdown-style.nvim の docs/design.md の D16)。カーソルの行の見出しは拡大しないので、メニューが覆う拡大の文字はない。

markdown-style.nvim は、見出しの行の作り方を変えている。

- 画面に足す行は、どれもその行自身の折り返した行にする。`virt_lines` は使わない。予約行も、見出しの行の折り返した行になる。
- 予約行を上に置くと、見出しの文字の前に、1 行分の空きセルの inline の virt_text が来る。

この形で、見出しに入ったカーソルがどのバイトに来るかを比べた。

- 2026-12-17 に、markdown-style.nvim の試作 145768c の `tests/colprobe.py` で測った。結果は、同じリポジトリの `proto-results/colprobe-final.txt` にある。
- nvim は、PATH の Homebrew の nvim 0.13.0 である。窓は 60 列 20 行で、`dd`、`>>`、`V>` だけは 80 列 20 行である。
- GUI は使わない。試作のテストが、GUI の約束を真似て grid を読む。
- 各 1 回である。
- main は、今の markdown-style.nvim で、予約行は上の `virt_lines` である。上と下は、新しい形で、予約行をそれぞれ文字の行の上と下に置いた。
- 数は、カーソルが来たバイトで、0 から数える。

| 操作 | main | 上 | 下 |
|---|---|---|---|
| 本文の行のバイト 19 から `j` で H1 に入る | 11 | 0 | 11 |
| 同じく `k` で H1 に入る | 11 | 0 | 11 |
| `j` で H2 に入る | 14 | 0 | 14 |
| `k` で H2 に入る | 14 | 0 | 14 |
| `j` で H3 に入る | 16 | 0 | 16 |
| `k` で H3 に入る | 16 | 0 | 16 |
| H1 で `13\|` | 12 | 0 | 12 |
| H2 で `13\|` | 12 | 0 | 12 |
| H3 で `13\|` | 12 | 0 | 12 |
| #22 の `1G020\|dd` で H2 に入る | 14 | 0 | 14 |
| #22 の H1 で `2G013\|>>` | 12 | 0 | 12 |
| H1 で `2G013\|V>` | 12 | 0 | 12 |
| 1 行目のバイト 9 から、H1 を越えて `<C-v>jj` | 3 行ともバイト 9 | H1 だけバイト 0 | 3 行ともバイト 9 |
| H1 の末尾で `A` から `xyz` を打つ | 末尾に入る | 末尾に入る | 末尾に入る |

- 上では、どの道でも、カーソルが見出しの行のバイト 0 に来た。nvim が数える列に、文字の前の空きセルが入るからである (推論)。#22 で直した誤りが戻る。
- 下では、14 の場面のどれも、main と同じバイトに来た。
- 上の試作は、insert モードで見出しに入ったカーソルを、後から置き直していた。下では、置き直しが要らなかった。
- 折り返した H1 の上の `gj` と `gk` は、止まる場所が 3 つとも違った。折り返し方が違うからである (推論)。表には入れていない。

GUI は、予約行を下に置く規則だけを持つ。

- 規則は、版 1 の上と下を入れ替えたものである。拡大文字は、grid の最後の行にあるか、すぐ下のセルが空きセルか印のないセルであるものになる。予約行は、文字の行のすぐ下の行である。grid の最後の行の並びには、予約行がない ([拡大の並び](spec.md#拡大の並び-r92r94))。
- 予約行の条件は、ほかの並びのセルを見る。下の行の並びを先に決めるため、並びは最後の行から上へ作る。`Layout::runs` は、今までどおり行の順に並べる。
- 並びの文字は、g 倍の行を 2 行の上端に揃えて描く。baseline は `round(g × b)` である。版 1 の下端に揃える形を、上下で入れ替えた。g が 2 なら、どちらも 2 行をちょうど埋める。
- 予約行のない並びは、文字の行の外を切るので、文字の上の部分だけが見える。窓の下端で切れた見出しが、これに当たる。
- `Horizontal(n)` のカーソルは、版 1 と同じく、並びの 2 行の下端に置く。g が 2 より小さいと、文字の下に (2 − g) 行の隙間が残るが、背景とほかの形のカーソルも 2 行を占めるからである。
- 使う人は 1 人で、GUI もプラグインも同じ人が持つ。そのため、版 1 の描き方は残さない。版を選ぶ手順も作らない。プラグインは、版 2 だけを受け入れる。

下に置くと、次のことが起きる。どれも画面では確かめていない。

- `showbreak` のある窓で見出しが折り返すと、1 つ目のセグメントの予約行は、showbreak の文字で始まる。その文字は並びの列の範囲にある印のないセルなので、重ねのセルになり、最初の文字の下の部分を覆う (推論。golden の scale.toml の showbreak のケース)。
- 補完のメニューは、カーソルの行のすぐ下に出る。カーソルの行の見出しを拡大して描くプラグインでは、メニューが見出しの下半分を覆う。D49 が上を選んだ場面である。

## 出典

- [winit PR #4374](https://github.com/rust-windowing/winit/pull/4374)
- [winit issue #3617](https://github.com/rust-windowing/winit/issues/3617)
- [macSKK InputController.swift](https://github.com/mtgto/macSKK/blob/main/macSKK/InputController.swift)
- [macSKK issue #119](https://github.com/mtgto/macSKK/issues/119)
- [macSKK issue #415](https://github.com/mtgto/macSKK/issues/415)
- [macSKK issue #442](https://github.com/mtgto/macSKK/issues/442)
- [WezTerm window/src/os/macos/window.rs](https://github.com/wezterm/wezterm/blob/main/window/src/os/macos/window.rs)
- [WezTerm freetype_load_flags](https://wezterm.org/config/lua/config/freetype_load_flags.html)
- [WezTerm wezterm-gui/src/termwindow/webgpu.rs](https://github.com/wezterm/wezterm/blob/main/wezterm-gui/src/termwindow/webgpu.rs)
- [winit winit-appkit/src/view.rs](https://github.com/rust-windowing/winit/blob/master/winit-appkit/src/view.rs)
- [Neovim src/nvim/msgpack_rpc/channel.c](https://github.com/neovim/neovim/blob/master/src/nvim/msgpack_rpc/channel.c)
- [Neovim src/nvim/msgpack_rpc/channel.c (v0.12.6)](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/msgpack_rpc/channel.c)
- [Neovim runtime/doc/api-ui-events.txt](https://github.com/neovim/neovim/blob/master/runtime/doc/api-ui-events.txt)
- [Ghostty src/config/Config.zig](https://github.com/ghostty-org/ghostty/blob/main/src/config/Config.zig)
- [kitty kitty/options/definition.py](https://github.com/kovidgoyal/kitty/blob/master/kitty/options/definition.py)
- [Neovim src/nvim/tui/tui.c](https://github.com/neovim/neovim/blob/master/src/nvim/tui/tui.c)
- [Neovim src/nvim/ui.c](https://github.com/neovim/neovim/blob/master/src/nvim/ui.c)
- [nvim-qt src/gui/shell.cpp](https://github.com/equalsraf/neovim-qt/blob/master/src/gui/shell.cpp)
- [Neovide src/editor/mod.rs](https://github.com/neovide/neovide/blob/main/src/editor/mod.rs)
- [Neovide src/window/mouse_manager.rs](https://github.com/neovide/neovide/blob/main/src/window/mouse_manager.rs)
- [WezTerm config/src/font.rs](https://github.com/wezterm/wezterm/blob/main/config/src/font.rs)
- [WezTerm wezterm-font/src/parser.rs](https://github.com/wezterm/wezterm/blob/main/wezterm-font/src/parser.rs)
- [WezTerm wezterm-font/src/lib.rs](https://github.com/wezterm/wezterm/blob/main/wezterm-font/src/lib.rs)
- [vim-fugitive autoload/fugitive.vim (3b753cf)](https://github.com/tpope/vim-fugitive/blob/3b753cf8c6a4dcde6edee8827d464ba9b8c4a6f0/autoload/fugitive.vim)
- [WezTerm custom_block_glyphs](https://wezterm.org/config/lua/config/custom_block_glyphs.html)
- [WezTerm wezterm-gui/src/termwindow/render/screen_line.rs](https://github.com/wezterm/wezterm/blob/main/wezterm-gui/src/termwindow/render/screen_line.rs)
- [WezTerm wezterm-surface/src/line/line.rs](https://github.com/wezterm/wezterm/blob/main/wezterm-surface/src/line/line.rs)
- [Alacritty alacritty/src/display/mod.rs](https://github.com/alacritty/alacritty/blob/master/alacritty/src/display/mod.rs)
- [Ghostty src/font/Metrics.zig](https://github.com/ghostty-org/ghostty/blob/main/src/font/Metrics.zig)
- [kitty kitty/core_text.m](https://github.com/kovidgoyal/kitty/blob/master/kitty/core_text.m)
- [Neovim src/nvim/tui/tui.c (v0.12.6)](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/tui/tui.c)
- [Neovim src/nvim/tui/terminfo_builtin.h (v0.12.6)](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/tui/terminfo_builtin.h)
- [Neovim src/nvim/highlight.c (v0.12.6)](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/highlight.c)
- [Neovim src/nvim/ui_compositor.c (v0.12.6)](https://github.com/neovim/neovim/blob/v0.12.6/src/nvim/ui_compositor.c)
- [WezTerm wezterm-gui/src/termwindow/render/screen_line.rs (b65608c)](https://github.com/wezterm/wezterm/blob/b65608c35ff43c8cc746945b48f1f6d96472e116/wezterm-gui/src/termwindow/render/screen_line.rs)
- [WezTerm wezterm-gui/src/glyphcache.rs (b65608c)](https://github.com/wezterm/wezterm/blob/b65608c35ff43c8cc746945b48f1f6d96472e116/wezterm-gui/src/glyphcache.rs)
- [WezTerm term/src/terminalstate/mod.rs (b65608c)](https://github.com/wezterm/wezterm/blob/b65608c35ff43c8cc746945b48f1f6d96472e116/term/src/terminalstate/mod.rs)
- [Ghostty src/renderer/generic.zig (69722b9)](https://github.com/ghostty-org/ghostty/blob/69722b9e8db99056eb19cbd707b8b0ca73ce834d/src/renderer/generic.zig)
- [Ghostty src/font/sprite/draw/special.zig (69722b9)](https://github.com/ghostty-org/ghostty/blob/69722b9e8db99056eb19cbd707b8b0ca73ce834d/src/font/sprite/draw/special.zig)
- [Ghostty src/font/Metrics.zig (69722b9)](https://github.com/ghostty-org/ghostty/blob/69722b9e8db99056eb19cbd707b8b0ca73ce834d/src/font/Metrics.zig)
- [Ghostty src/terminal/sgr.zig (69722b9)](https://github.com/ghostty-org/ghostty/blob/69722b9e8db99056eb19cbd707b8b0ca73ce834d/src/terminal/sgr.zig)
- [kitty kitty/cursor.c (fc466b3)](https://github.com/kovidgoyal/kitty/blob/fc466b3c2a44adb0075ff937b0e2ad98f8a012c6/kitty/cursor.c)
- [oil.nvim lua/oil/util.lua (d3733d9)](https://github.com/stevearc/oil.nvim/blob/d3733d933833a0e59b813ecec99341527adf0c28/lua/oil/util.lua)
- [Neovim issue #32539](https://github.com/neovim/neovim/issues/32539)
- [Neovim PR #40197](https://github.com/neovim/neovim/pull/40197)
- [Neovim src/nvim/ui.c (v0.13.0)](https://github.com/neovim/neovim/blob/v0.13.0/src/nvim/ui.c)
- [Neovim src/nvim/ui.c (v0.12.7)](https://github.com/neovim/neovim/blob/v0.12.7/src/nvim/ui.c)
- [Neovim PR #37624](https://github.com/neovim/neovim/pull/37624)
- [Neovim PR #39054](https://github.com/neovim/neovim/pull/39054)
- [github-markdown-css](https://github.com/sindresorhus/github-markdown-css)
