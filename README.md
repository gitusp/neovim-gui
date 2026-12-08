# neovim-gui

macOS 専用の、ほぼ何もしない Neovim GUI。タブ、分割、terminal、見た目の設定は nvim が持つ。GUI は nvim のモードを見て、キーを IME に通すかどうかだけを決める。

## 文書

- [設計の考え方](docs/philosophy.md): なぜ作るのか、何をしないのか。
- [要件](docs/requirements.md): ID 付きの要件と確認方法。
- [仕様](docs/spec.md): 構成、データの形、キーと IME の規則、core の公開 API。
- [判断と根拠](docs/decisions.md): 測定の結果と出典。
- [テスト](docs/testing.md): ゴールデンテストの形式と手動確認の一覧。

## テスト

```sh
cargo test -p neovim-gui-core --test golden
python3 tools/golden/golden.py check
cargo test -p neovim-gui
```

## .app

```sh
python3 tools/bundle.py
```

既定では `target/release/neovim-gui.app` ができる。`CARGO_TARGET_DIR` などで cargo の出力先を変えたときは、その中の実行ファイルの隣にできる。`build.target` に複数のターゲットを書いたときは、ターゲットごとに `.app` ができる。`bundle.py` は、作った `.app` のパスを最後に表示する。bundle ID は `io.github.gitusp.neovim-gui` である。`/Applications` などに置くのは、使う人が行う。

`.app` は、作ったときのコミットを持つ。動いている GUI のコミットは、nvim の中で `vim.api.nvim_get_chan_info(vim.api.nvim_list_uis()[1].chan).client.version.commit` で読める。Finder の「情報を見る」のバージョンにも出る。

## Finder から開く

Finder や Dock から開いたファイルのパスは、init.lua の User autocmd `NeovimGuiOpen` に届く。GUI は自分ではファイルを開かない。autocmd がなければ、何も起こらない。autocmd の例は [spec.md のファイルを開く](docs/spec.md#ファイルを開く-r8) にある。

## ライセンス

[MIT License](LICENSE-MIT) と [Apache License 2.0](LICENSE-APACHE) のどちらかを選んで使える。

ただし、`assets/icon/` のアイコンは、Jason Long による [Neovim のロゴ](https://neovim.io/) に基づき、[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/) で使う。詳しくは [assets/icon/README.md](assets/icon/README.md) にある。この GUI は Neovim の公式のものではない。
