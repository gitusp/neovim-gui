# WezTerm からの移行

この文書は、GUI に移るときに dot-files と Karabiner-Elements で変えた設定の記録である。表の作業は、すべて済んでいる。

GUI の bundle ID は `local.neovim-gui` である。

## 先に済ませた変更

次の変更は WezTerm と WezNote に害がないので、GUI が動く前に済ませた。`~/.zprofile` と `~/.zshrc` は dot-files の管理外である。

| 設定 | 場所 | 作業 | 理由 |
|---|---|---|---|
| `export PATH="/opt/homebrew/opt/llvm/bin:$PATH"` | `~/.zshrc` から `~/.zprofile` へ | 移した。 | `zsh -lc` は `.zshrc` を読まないので、`-lc` で起動した nvim に clangd が渡らなかった。[decisions.md の D10](decisions.md#d10-nvim-は-login-shell-経由で起動する) を参照。 |
| `eval "$(mise activate zsh)"` | `~/.zshrc` | 消した。代わりに `~/.zprofile` で `$HOME/.local/share/mise/shims` を `PATH` に足した。 | hook で動く形では、`zsh -lc` に node が渡らない。shims は hook なしで動き、作業ディレクトリの `mise.toml` でバージョンを選ぶ。mise のヘルプによると、shims は `mise activate` のすべての機能には対応しない。`mise.toml` の `[env]` と `[hooks]` は、今は使っていない。 |
| `vim.o.guifont = "PlemolJP Console NF Medium:h12:w7"`、`vim.o.linespace = 2` | `.config/nvim/init.lua` | 足した。 | 足す前は `guifont` がなく、GUI は nvim の既定値の 2 番目の Menlo を使っていた。Menlo には Nerd Font のアイコンがない。CoreText は、U+E000–U+F8FF のアイコンに LastResort を選び、`?` の箱を描いた。U+F0000 以上のアイコンには PlemolJP を選んだので、一部のアイコンだけが出ていた。WezTerm と同じフォントにすると、lualine のアイコンがすべて出た (GitHub issue #3)。WezTerm のセルは、表示倍率 2 で 14 × 32 ピクセルである。`w7` で、GUI のセルの幅も 14 ピクセルになる。`linespace` は整数なので、高さは 32.2 ピクセルになる。terminal の中の nvim は `guifont` と `linespace` を使わないので、WezTerm には影響しない。 |

## 残す設定

| 設定 | 場所 | 残す理由 |
|---|---|---|
| `ctrl + ; to eisuu` | Karabiner、全アプリ | IME の切り替えキーとして使う。 |
| `escape` と `tab` の入れ替え | Karabiner の simple modifications、全アプリ | `<Esc>` は Tab の位置のキーで打つ。GUI に届くのは keycode `0x35` の `<Esc>` なので、GUI のために変える必要はない。 |

## GUI に移るときに変えた設定

| 設定 | 場所 | 作業 | 理由 |
|---|---|---|---|
| `ModeChanged *:n` で macism を呼ぶ autocmd | `.config/nvim/lua/config/autocmds.lua` | 消した。 | GUI では normal と `:` が生のキーになるので、ascii に戻す必要がない。残すと、normal を挟むたびにかなモードが消える。[decisions.md の D7](decisions.md#d7--は生のキー検索は-ime-を通し入力ソースは切り替えない) を参照。 |
| `Add eisuu to escape`、`Add eisuu to c-[` | Karabiner、全アプリ | 消した。 | `<Esc>` の前に英数キーを送らないので、GUI では `<Esc>` の後にかなモードが残る。macSKK は `cancel` に割り当てていない `<Esc>` を確定の文字列として送り、GUI はそれを nvim に送る ([D20](decisions.md#d20-inserttext-の制御文字は取り除かない))。 |
| `c-h to delete_or_backspace` | Karabiner | 除外する bundle ID に `^local\.neovim-gui$` を足した。`^local\.weznote$` は消した。 | 足さないと、GUI では `C-h` が Backspace に変わり、nvim に `<C-H>` が届かない。 |
| `control + i to tab`、`c-m to return_or_enter` | Karabiner | GUI を除外する条件を足した。 | GUI は `C-i` と `C-m` を `<C-I>` と `<C-M>` として nvim に送る。割り当てのない `<C-I>` と `<C-M>` を、nvim は `<Tab>` と `<CR>` として扱う。`<Tab>` と `<CR>` の割り当ても、`<C-I>` と `<C-M>` で動く。nvim 0.12.6 を `--clean -n -i NONE --headless` で起動し、別の nvim から `--remote-send` でキーを 1 回ずつ送って確かめた。 |
| `ctrl + , to toggle weznote` | Karabiner | 消した。 | WezNote を使わなくなったため。 |
| `wezterm cli` を呼ぶ `<C-w>%`、`<C-w>"`、`<C-w>z` などの割り当て | `.config/nvim` の smart-splits の設定 | smart-splits ごと消した。 | GUI の中で押すと `wezterm cli` が動き、起動中の別の WezTerm のペインを操作するおそれがあった。 |

## WezTerm とともに消した設定

GUI が WezTerm と WezNote を置き換えたので、WezTerm のための設定を消した。

| 設定 | 場所 | 作業 |
|---|---|---|
| `fast c-w c-{j,[} strips ctrl in terminal apps` | Karabiner | 消した。 |
| `Add eisuu to c-\ in terminal apps` | Karabiner | 消した。 |
| `.config/wezterm/` と、それを指す `~/.config/wezterm` | dot-files | 消した。 |
| WezNote.app | `/Applications` | ゴミ箱に移した。 |

## WezTerm に依存したまま残るもの

| 設定 | 場所 | 依存 |
|---|---|---|
| `multi-agent` skill | dot-files の `claude/skills/multi-agent/SKILL.md` | `$WEZTERM_PANE` と `wezterm cli split-pane` で、Claude Code のペインを開く。WezTerm の中から起動した GUI は、`$WEZTERM_PANE` を受け継ぐ。そのとき、この skill は WezTerm の側のペインを操作するおそれがある。 |
