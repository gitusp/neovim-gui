# WezTerm からの移行

この文書は、GUI を日常的に使い始めるときに、dot-files と Karabiner-Elements で変える設定の一覧である。[先に済ませた変更](#先に済ませた変更) を除き、GUI が動くまでは、どれも変えない。今の設定は WezTerm と WezNote で使っているからである。

GUI の bundle ID は `local.neovim-gui` とする。

## 先に済ませた変更

次の変更は WezTerm と WezNote に害がないので、GUI が動く前に済ませた。`~/.zprofile` と `~/.zshrc` は dot-files の管理外である。

| 設定 | 場所 | 作業 | 理由 |
|---|---|---|---|
| `export PATH="/opt/homebrew/opt/llvm/bin:$PATH"` | `~/.zshrc` から `~/.zprofile` へ | 移した。 | `zsh -lc` は `.zshrc` を読まないので、`-lc` で起動した nvim に clangd が渡らなかった。[decisions.md の D10](decisions.md#d10-nvim-は-login-shell-経由で起動する) を参照。 |
| `eval "$(mise activate zsh)"` | `~/.zshrc` | 消した。代わりに `~/.zprofile` で `$HOME/.local/share/mise/shims` を `PATH` に足した。 | hook で動く形では、`zsh -lc` に node が渡らない。shims は hook なしで動き、作業ディレクトリの `mise.toml` でバージョンを選ぶ。mise のヘルプによると、shims は `mise activate` のすべての機能には対応しない。`mise.toml` の `[env]` と `[hooks]` は、今は使っていない。 |
| `vim.o.guifont = "PlemolJP Console NF Medium:h12:w7"`、`vim.o.linespace = 2` | `.config/nvim/init.lua` | 足した。 | 足す前は `guifont` がなく、GUI は nvim の既定値の 2 番目の Menlo を使っていた。Menlo には Nerd Font のアイコンがない。CoreText は、U+E000–U+F8FF のアイコンに LastResort を選び、`?` の箱を描いた。U+F0000 以上のアイコンには PlemolJP を選んだので、一部のアイコンだけが出ていた。WezTerm と同じフォントにすると、lualine のアイコンがすべて出た (GitHub issue #3)。WezTerm のセルは、表示倍率 2 で 14 × 32 ピクセルである。`w7` で、GUI のセルの幅も 14 ピクセルになる。`linespace` は整数なので、高さは 32.2 ピクセルになる。terminal の中の nvim は `guifont` と `linespace` を使わないので、WezTerm には影響しない。 |
| `Add eisuu to escape`、`Add eisuu to c-[` | Karabiner、全アプリ | 消した。 | `<Esc>` の前に英数キーを送らないので、GUI でも WezTerm でも、`<Esc>` の後にかなモードが残る。macSKK は `cancel` に割り当てていない `<Esc>` を確定の文字列として送り、GUI はそれを nvim に送る ([D20](decisions.md#d20-inserttext-の制御文字は取り除かない))。 |

## 残す設定

| 設定 | 場所 | 残す理由 |
|---|---|---|
| `ctrl + ; to eisuu` | Karabiner、全アプリ | IME の切り替えキーとして使う。 |
| `escape` と `tab` の入れ替え | Karabiner の simple modifications、全アプリ | `<Esc>` は Tab の位置のキーで打つ。GUI に届くのは keycode `0x35` の `<Esc>` なので、GUI のために変える必要はない。 |

## GUI を使い始めるときに変える設定

| 設定 | 場所 | 作業 | 理由 |
|---|---|---|---|
| `ModeChanged *:n` で macism を呼ぶ autocmd | `.config/nvim/lua/config/autocmds.lua` | 消す。WezTerm でも nvim を使い続けるなら、`vim.env.WEZTERM_PANE` があるときだけ作る。 | GUI では normal と `:` が生のキーになるので、ascii に戻す必要がない。残すと、normal を挟むたびにかなモードが消える。[decisions.md の D7](decisions.md#d7--は生のキー検索は-ime-を通し入力ソースは切り替えない) を参照。 |
| `c-h to delete_or_backspace` | Karabiner | 除外する bundle ID に `^local\.neovim-gui$` を足す。 | 足さないと、GUI では `C-h` が Backspace に変わり、nvim に `<C-H>` が届かない。 |
| `control + i to tab`、`c-m to return_or_enter` | Karabiner、全アプリ | GUI で `<C-I>` と `<C-M>` を `<Tab>` と `<CR>` から区別したければ、GUI を除外する条件を足す。 | 今のままだと、GUI は `C-i` と `C-m` を受け取れない。区別しないなら変えなくてよい。 |
| `ctrl + , to toggle weznote` | Karabiner | WezNote を GUI に置き換えるなら、bundle ID を `local.neovim-gui` に変える。 | WezNote の代わりに GUI を前面に出すため。 |
| `require("config.wezterm")` | `.config/nvim/init.lua` | `vim.env.WEZTERM_PANE` があるときだけ読み込む。 | GUI の中で `<C-w>%` などを押すと `wezterm cli` が動き、起動中の別の WezTerm のペインを操作するおそれがある。`nvim_ui_send` は `stdout_tty` を持つ UI にしか届かないので、GUI には影響しない。 |

## WezTerm を使わなくなったときに消す設定

GUI に移った後も WezTerm を使う間は、次の設定を残す。これらは bundle ID で WezTerm に限定されているので、GUI には効かない。

| 設定 | 場所 |
|---|---|
| `fast c-w c-{j,[} strips ctrl in terminal apps` | Karabiner |
| `Add eisuu to c-\ in terminal apps` | Karabiner |
| `.config/wezterm/` と `.config/nvim/lua/config/wezterm.lua` | dot-files |
| WezNote.app | `/Applications` |
