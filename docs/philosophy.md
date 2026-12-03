# 設計の考え方

この文書は、この GUI がなぜ存在し、何をしないかを説明する。個々の要件は [requirements.md](requirements.md) に、実装の形は [spec.md](spec.md) に、判断の根拠となった測定は [decisions.md](decisions.md) にある。

## 何を作るのか

macOS 専用の、ほぼ何もしない Neovim GUI を作る。

今までは WezTerm の中で nvim を使ってきた。これからは逆に、nvim を主役にして、terminal は nvim の `:terminal` で使う。タブ、分割、terminal、色、カーソルの形は nvim がすでに持っている。GUI は nvim を画面とキーボードにつなぐだけにする。

ハイライトの属性は、nvim の TUI が terminal に描かせるのと同じ範囲で描く。例外は 2 つある。アニメーションになる `blink` は描かない ([spec.md の描かない属性](spec.md#描かない属性-r44))。拡大の印が付いたセルは、TUI と違い、文字を大きく描く ([D50](decisions.md#d50-拡大の印はext_hlstate-で届くグループの名前で伝える))。

## GUI を作る理由は 2 つ

terminal の中の nvim と比べて、GUI にしかできないことは 2 つある。

### キーを IME に通すかを決める

1 つ目は、nvim のモードを知った上で、キーを IME に通すか決めることだ。

terminal は nvim のモードを知らない。だから WezTerm では、normal モードでも IME がかなモードのままだと `j` が変換に吸われる。`ModeChanged` から macism を起動して ascii に戻すこともできるが、切り替えが終わるまで約 20 ms 以上かかる。

この GUI は nvim から `mode_change` を受け取る。insert、検索や `input()` の cmdline、terminal の間だけキーを IME に通す。それ以外のモードと `:` のコマンドラインでは、IME の状態に関係なく、生のキーを nvim に送る。GUI は入力ソースを切り替えないので、かなモードは normal を挟んでも残る。

### nvim が空けたセルに、文字を大きく描く

2 つ目は、文字をセルより大きく描くことだ。terminal は、どの文字も 1 つか 2 つのセルに描く。Obsidian のように、markdown の見出しを大きく見ながら編集するには、GUI が要る。

それでも、配置は nvim が持つ。プラグインが、大きな文字に要るセルを、extmark で grid の中に空ける。nvim は、空けたセルを含めて、カーソル、折り返し、検索、補完のメニューを、今までどおり grid のセルで扱う。GUI は、印の付いたセルの上に、文字を大きく描くだけである。GUI は markdown を知らない。

どのセルに印を付けるかは、このリポジトリの `lua/` にあるプラグインが決める。プラグインは、使う人が init.lua で有効にしたときだけ動く。TUI では何もしない ([D49](decisions.md#d49-大きな見出しはnvim-が空けたセルに-gui-が描く))。

## 原則

1. **nvim がすべてを持つ。** 機能が nvim で実現できるなら、GUI には入れない。
2. **設定の置き場所は init.lua の 1 か所にする。** フォントと行間は nvim の `guifont` と `linespace` で決める。GUI 用の設定ファイルは作らない。nvim に対応するオプションがない見た目は、GUI に固定で持つ。
3. **IME は WezTerm と同じ品質で扱う。** macSKK が使えることを最低条件にする。macSKK をまともに扱える terminal は少ない。この GUI は、その少数と同じ扱い方を明示的な規則として持つ。
4. **速さは起動の並行化で得る。** nvim を先に起動し、window と GPU の準備をその裏で行う。nvim が最初の画面を出すまでに約 60 ms かかるので、GPU の初期化にかかる約 10 ms はその中に隠れる。
5. **小さく保つ。** 追加するのは、測った問題か、実際に困った場面があるときだけにする。
6. **macOS 専用にする。** IME 層を自前で書くので、どのみち移植はできない。その代わり、描画も Metal を直接使い、依存を減らす。

## やらないこと

次の機能は作らない。必要になったら、この一覧を更新してから作る。

- マウス操作。設定は `mouse=""` で、使っていない。
- メニュー、タブバー、分割、設定画面。
- 貼り付け。Cmd+V も、ほかの Cmd 付きのキーと同じく `<D-v>` として送る。init.lua で `<D-v>` を `nvim_paste` に割り当てれば、モードごとの扱いは `vim.paste` が決める。
- `ext_multigrid`、`ext_cmdline`、`ext_messages`、`ext_popupmenu` などの拡張 UI。cmdline とメッセージは ui2 が grid の中に描く。
- 合字、スムーズスクロール、カーソルのアニメーション。
- 配置を決めること。大きな文字も、nvim が grid の中に空けたセルに描く。GUI は、grid の行と列の数も、セルの大きさも変えない。
- markdown などのファイルの形式を解釈すること。見出しを見つけて印を付けるのは、プラグインである。
- 入力ソースの切り替え。GUI は経路を決めるだけで、IME の状態は変えない。
- ファイルの開き方を決めること。Finder や Dock から開くファイルは、GUI がパスを nvim の User autocmd に渡すだけにする。`:edit` で開くか `:tabedit` で開くかは、init.lua で決める。
- Linux と Windows への対応。

## 前提が弱いところ

「terminal は nvim の中で使う」という前提で、一番弱いのは GUI ではなく `:terminal` の速さだ。30.7 MB の出力を流すと、`scrollback=10000` で 9.3 秒かかった。ビルドログのような普段の用途では困らないが、巨大なログを流す用途には向かない。詳しくは [decisions.md](decisions.md#d9-terminal-は-nvim-の-terminal-を使う) を参照する。

大きな見出しの前提で一番弱いのは、窓ごとの配置に使う `nvim__ns_set` が、nvim の実験的な API であることだ。この API が変われば、幅の違う窓に同じバッファを出したとき、見出しを 1 行に縮めて描くことになる ([D52](decisions.md#d52-窓より広い見出しは大きいまま折り返す))。
