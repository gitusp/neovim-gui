# neovim-gui

macOS 専用の、ほぼ何もしない Neovim GUI。設計の正は `docs/` にある。

- [docs/philosophy.md](docs/philosophy.md): なぜ作るのか、何をしないのか。
- [docs/requirements.md](docs/requirements.md): ID 付きの要件。
- [docs/spec.md](docs/spec.md): 構成、規則、`crates/core` の公開 API。
- [docs/decisions.md](docs/decisions.md): 判断の根拠となった測定。
- [docs/testing.md](docs/testing.md): ゴールデンテストの形式。
- [docs/migration.md](docs/migration.md): dot-files と Karabiner の移行作業。

## コマンド

```sh
cargo test -p neovim-gui-core --test golden
python3 tools/golden/golden.py check
python3 tools/golden/golden.py record
cargo test -p neovim-gui
python3 tools/bundle.py
```

## 規則

- `golden/` の期待値を、実装に合わせて書き換えない。期待値が誤っていると思ったら、まず `docs/` と照らし合わせる。docs が誤っていれば docs を先に直し、同じコミットで期待値を直し、理由をコミットメッセージに書く。
- `golden.py record` で記録し直すのは、nvim の版が変わったときと、シナリオを足すか変えたときだけにする。記録し直したら `check` を 2 回続けて通す。
- `crates/core` は AppKit、Metal、CoreText に依存させない。公開 API を変えるときは、先に `docs/spec.md` を直す。
- 仕様が曖昧なら、推測で実装せず、`docs/` を直してから実装する。
- nvim を動かすスクリプトやテストは、必ず `--clean -n -i NONE` を付ける。ユーザーの設定では動かさない。起動した nvim は必ず終了させる。
- 測った数字を docs に書くときは、回数、ばらつき、条件、nvim の版を一緒に書く。
- コミットは小さく分ける。各コミットの終わりに、関係するテストのカテゴリが通ることを確かめる。
- docs は日本語で、既存の文体に合わせて書く。1 文に 1 つのことを書く。
