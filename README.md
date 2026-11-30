# neovim-gui

macOS 専用の、ほぼ何もしない Neovim GUI。タブ、分割、terminal、見た目の設定は nvim が持つ。GUI は nvim のモードを見て、キーを IME に通すかどうかだけを決める。

## 文書

- [設計の考え方](docs/philosophy.md): なぜ作るのか、何をしないのか。
- [要件](docs/requirements.md): ID 付きの要件と確認方法。
- [仕様](docs/spec.md): 構成、データの形、キーと IME の規則、core の公開 API。
- [判断と根拠](docs/decisions.md): 測定の結果と出典。
- [テスト](docs/testing.md): ゴールデンテストの形式と手動確認の一覧。
- [WezTerm からの移行](docs/migration.md): GUI に移るときに変えた dot-files と Karabiner の設定。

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

`target/release/neovim-gui.app` ができる。bundle ID は `local.neovim-gui` である。`/Applications` などに置くのは、使う人が行う。

## ライセンス

[MIT License](LICENSE-MIT) と [Apache License 2.0](LICENSE-APACHE) のどちらかを選んで使える。
