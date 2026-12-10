# 要件

この文書は GUI が満たす要件の一覧である。各要件には ID と確認方法を付ける。実装の形は [spec.md](spec.md) にある。

確認方法の記号は次のとおり。

- **G**: ゴールデンテストで自動確認する。[testing.md](testing.md) を参照。
- **M**: 実機で手動確認する。[testing.md](testing.md#手動で確認すること) の一覧を使う。
- **P**: 測定して予算と比べる。

## R1 起動と終了

| ID | 要件 | 確認 |
|---|---|---|
| R1.1 | GUI は起動直後に、login shell 経由で `nvim --embed` を起動する。Dock から起動しても、shell で設定した `PATH` が nvim に渡る。 | M |
| R1.2 | GUI は nvim の起動を先に始め、window と GPU の準備をその間に行う。 | P |
| R1.3 | GUI は起動引数を受け付けない。起動引数を nvim にも渡さない。 | M |
| R1.4 | nvim が終了したら、GUI も終了する。 | M |
| R1.5 | GUI は bundle ID を持つ `.app` として起動する。macSKK はアプリ別の設定を bundle ID で見分ける。 | M |
| R1.6 | GUI は起動時に、アプリの既定値として `ApplePressAndHoldEnabled = NO` を登録する。 | M |
| R1.7 | `.app` のアイコンは Neovim のロゴから作る。ロゴの作者とライセンス (CC BY 3.0) を、リポジトリと `.app` の両方に示す。 | M |
| R1.8 | Dock から起動したとき、nvim の作業ディレクトリは `HOME` になる。ターミナルから `/` 以外で起動したときは、その作業ディレクトリのままである。 | M |
| R1.9 | nvim を動かせないときは、GUI は理由を画面に示してから終わる。Dock から起動したときも、何も示さずに終わることはない。 | M |
| R1.10 | GUI は `nvim_set_client_info` の `version` の `commit` に、`.app` を作ったコミットを入れる。nvim の中からは読める。`:terminal` などの子プロセスには渡らない。 | G, M |

## R2 nvim との接続

| ID | 要件 | 確認 |
|---|---|---|
| R2.1 | GUI は `nvim_ui_attach(cols, rows, {ext_linegrid = true, ext_hlstate = true, rgb = true})` で接続する。ほかの `ext_*` は使わない。`ext_hlstate` は、[倍率の印](spec.md#倍率の印-r91) と [画像の印](spec.md#画像の印-r105-r106) を読むために使う。 | G |
| R2.2 | GUI は redraw イベントを届いた順に UI の状態へ適用し、画面は `flush` を受け取ったときだけ描く。 | G |
| R2.3 | GUI は、nvim の stdout から読んだバイト列が msgpack の途中で切れていても、正しく復元する。 | G |
| R2.4 | GUI は [spec.md の対応イベント](spec.md#対応する-redraw-イベント-r24) をすべて扱い、それ以外のイベントは無視する。 | G |
| R2.5 | UI の状態を書き換えるのは main スレッドだけにする。 | M |
| R2.6 | GUI は nvim への書き込みで main スレッドを止めない。 | M |
| R2.7 | nvim が描ける速さより多く `flush` を送っても、GUI の画面とキー入力は遅れを溜めない。手元に後の `flush` があれば、前の `flush` は描かない。 | M |

## R3 キー入力と IME

| ID | 要件 | 確認 |
|---|---|---|
| R3.1 | GUI は、キーを IME に通すかどうかを、nvim の最新のモード、cmdline の種類、修飾キーで決める。表は [spec.md のルート表](spec.md#ルート表-r31-r32-r310-r314) にある。例外は R3.14 の `<Esc>` だけである。 | G |
| R3.2 | IME に通さないキーは、IME の状態に関係なく、生のキーとして nvim に送る。 | G |
| R3.3 | 生のキーは nvim のキー記法に変換する。変換結果は、nvim が受け取って `keytrans` したときに同じ文字列に戻る形にする。 | G |
| R3.4 | IME に通したキーで、IME が callback を 1 つも呼ばなかった場合、GUI は何も送らない。macSKK の `l`、`q`、`C-j` によるモード切り替えがこれに当たる。 | G |
| R3.5 | `insertText` で届いた文字列は、marked text の有無に関係なく nvim に送る。制御文字も取り除かない。`<` は `<lt>` にする。 | G |
| R3.6 | `setMarkedText` で届いた文字列は preedit として持ち、nvim には送らない。制御文字は取り除く。取り除いた結果が空なら preedit を消す。 | G |
| R3.7 | `doCommandBySelector` が呼ばれたキーは、selector を使わず、元のキーを生のキーとして変換して送る。 | G |
| R3.8 | 経路が IME から生に変わったとき、preedit が残っていれば、GUI は IME の marked text を破棄し、preedit を消す。 | G |
| R3.9 | `firstRectForCharacterRange` は、渡された範囲を無視して、preedit の開始位置にあたるセルの矩形をスクリーン座標で返す。 | M |
| R3.10 | Cmd 付きのキーも `<D-…>` として nvim に送る。 | G |
| R3.11 | GUI は入力ソースを切り替えない。IME がかなモードのままでも、生の経路のキーは正しく届く。 | M |
| R3.12 | macSKK で [testing.md の手動確認](testing.md#手動で確認すること) の操作がすべて期待どおりに動く。 | M |
| R3.13 | GUI は attach の後に、cmdline の種類と、カーソルの前後の文字列を知らせるフックを nvim に入れる。フックの内容は [spec.md のフック](spec.md#フック-r313) にある。 | G |
| R3.14 | ルート表で IME を通すキーでも、preedit がないときの `<Esc>` は IME に通さず、生のキーとして送る。preedit があるときは IME に通す。 | G |
| R3.15 | GUI が IME に見せる文書は、nvim が IME を通して編集している 1 行である。insert モードではカーソルの行、`/`、`?`、`@` の cmdline では cmdline の文字列である。preedit は、カーソルの位置に挟まっているものとして数える。ほかのモードでは、文書はない。規則は [spec.md の IME に見せる文書](spec.md#ime-に見せる文書-r315) にある。 | G |
| R3.16 | `selectedRange`、`markedRange`、`attributedSubstringForProposedRange` は、IME に見せる文書の中の位置で答える。値は [spec.md の NSTextInputClient](spec.md#nstextinputclient-r39-r316) にある。 | G, M |

## R4 描画

| ID | 要件 | 確認 |
|---|---|---|
| R4.1 | GUI は Metal と CAMetalLayer で描く。ブロック要素 (R4.10) と罫線 (R4.11) を除き、文字の形は CoreText でラスタライズし、atlas に入れる。 | M |
| R4.2 | 全角文字は、nvim が決めた 2 セル分の幅で描く。フォントの文字幅は使わない。 | G, M |
| R4.3 | preedit はカーソル位置に重ねて描き、下線を付ける。grid の右端に収まらなければ、収まるまで左にずらす。grid の内容は変えない。 | M |
| R4.4 | `hl_attr_define` の前景色、背景色、特殊色、bold、italic、underline、undercurl、strikethrough、reverse、dim、conceal、overline を描き分ける。underdouble、underdotted、underdashed は underline として描く。standout は reverse として描く。 | G, M |
| R4.5 | カーソルの形は `mode_info_set` と `mode_change` に従う。 | M |
| R4.6 | grid で埋まらない端の部分とウィンドウの背景は、既定の背景色で塗る。 | M |
| R4.7 | 大きさの要求を nvim に送ってから返事が届くまでは、grid の大きさがウィンドウから計算した大きさと合わないフレームを表示しない。 | M |
| R4.8 | IME が preedit の中の範囲を選んでいるとき、preedit のカーソルはその範囲の終わりに描く。 | G, M |
| R4.9 | `insertText` の確定か、経路が IME から生に変わったことで preedit が消えるときは、すぐには描き直さない。preedit は、nvim の次の flush のフレームで消す。 | G, M |
| R4.10 | ブロック要素 (U+2580 から U+259F) は、フォントの字形を使わず、セルを区切った矩形で描く。隣り合うブロック要素の間に隙間を作らない。 | M |
| R4.11 | 罫線 (U+2500 から U+257F の 128 文字) は、フォントの字形を使わず、GUI が決めた太さの線で描く。隣のセルの罫線とは、列の境目でも行の境目でも隙間なくつながる。斜めに並べた斜線も、行の境目で隙間なくつながる。 | M |
| R4.12 | カーソルの hl の `blend` が 100 なら、カーソルを描かない。 | G, M |

## R5 見た目

| ID | 要件 | 確認 |
|---|---|---|
| R5.1 | フォントは nvim の `guifont` で決める。カンマ区切りの一覧、`hN`、`wN` を解釈する。 | G |
| R5.2 | 行間は nvim の `linespace` で決める。単位はポイントにする。 | G |
| R5.3 | `guifont` と `linespace` が変わったら、atlas を作り直し、`nvim_ui_try_resize` を送る。 | M |
| R5.4 | フォントにない文字は CoreText に代わりのフォントを探させる。bold と italic の書体がなければ合成する。 | M |
| R5.5 | タイトルバーは表示しない。ウィンドウの位置と大きさは自動保存する。 | M |
| R5.6 | 表示倍率の違うディスプレイに移ったら、atlas を作り直し、`nvim_ui_try_resize` を送る。 | M |

## R6 ウィンドウ

| ID | 要件 | 確認 |
|---|---|---|
| R6.1 | ウィンドウの大きさが変わったら、`nvim_ui_try_resize` を送る。grid の大きさは [spec.md のレイアウト](spec.md#レイアウト-r61) で計算する。 | G |
| R6.2 | フォーカスが変わったら、`nvim_ui_set_focus` を送る。 | M |
| R6.3 | `set_title` を受け取ったら、ウィンドウのタイトルを変える。 | G |
| R6.4 | 閉じるボタンでは `confirm qa` を実行する。nvim が終了を拒んだら、ウィンドウは閉じない。 | M |
| R6.5 | nvim が `:set columns`、`:set lines`、modeline で grid の大きさを自分で変えたら、GUI はウィンドウから計算した大きさの `nvim_ui_try_resize` を送り直す。nvim がその大きさを受け付けなくても、送り直しを繰り返さない。nvim が送り直した大きさを打ち消し続けても、ウィンドウの大きさが変わるか、GUI が `nvim_input` を送るか、ウィンドウがフォーカスを得るまでは、2 回より多く送り直さない。 | M |

## R7 速さの予算

| ID | 要件 | 確認 |
|---|---|---|
| R7.1 | GPU の初期化は、nvim の最初の `flush` より前に終わる。予算は 30 ms。shader のキャッシュがある起動で測る。 | P |
| R7.2 | 最初のフレームは、main が nvim の最初の `flush` を扱ってから 10 ms 以内に表示する。リサイズの往復を含む。`flush` が届いてから main が扱うまでの待ちは数えない。shader のキャッシュがある起動で測る。 | P |
| R7.3 | キーを押してから画面が変わるまでの時間を測り、WezTerm と比べる。予算は測ってから決める。 | P |

## R8 ファイルを開く

| ID | 要件 | 確認 |
|---|---|---|
| R8.1 | `.app` は、`public.data` のファイルを開けるアプリとして宣言する。既定のアプリを奪わないように、`LSHandlerRank` は `Alternate` にする。ディレクトリは宣言しない。 | M |
| R8.2 | Finder の「このアプリケーションで開く」、Finder でのダブルクリック、Dock のアイコンへのドロップで届いたファイルを、GUI は自分では開かない。GUI はパスを、User autocmd `NeovimGuiOpen` の `data.paths` に入れて nvim に渡す。パスは shell にも Vim のコマンド行にも入れない。 | G, M |
| R8.3 | 起動していない GUI でファイルを開いたときも、`NeovimGuiOpen` の autocmd は、init.lua が定義した後に起こる。 | M |
| R8.4 | pattern が `NeovimGuiOpen` の User autocmd がなければ、何も起こらない。GUI も nvim も、ファイルを開かず、メッセージも出さない。 | G |

## R9 大きさを変えて描く文字

| ID | 要件 | 確認 |
|---|---|---|
| R9.1 | GUI は、`hl_attr_define` の `info` にあるグループの名前 `NeovimGuiScaleNNN` と `NeovimGuiScalePad` を、倍率の印として読む。規則は [spec.md の倍率の印](spec.md#倍率の印-r91) にある。 | G |
| R9.2 | GUI は、拡大の並びの文字を、印の倍率で大きく、予約行と文字の行の 2 行にまたがって描く。文字の位置は [spec.md の拡大の並び](spec.md#拡大の並び-r92r95) の式で決める。GUI は、grid の行と列の数も、セルの大きさも変えない。 | G, M |
| R9.3 | 並びのすぐ上の行が予約行でなければ、GUI は並びを文字の行の中だけで描く。下の行は使わない。 | G, M |
| R9.4 | 予約行の中で、並びの列の範囲にある印のないセルは、並びの文字の上に重ねて描く。補完のメニューがこれに当たる。float が並びの空きセルを覆い、並びがそこで短く切れたときは、最後の文字がはみ出す列の float のセルも、文字の上に重ねて描く。 | G, M |
| R9.5 | すぐ下のセルと同じ文字列と同じ hl を持つセルは、拡大する文字として扱わない。showbreak と breakindent のセルがこれに当たる。 | G |
| R9.6 | 並びの各文字の背景色は、その文字の区間の 2 行全体を塗る。Visual と検索の色は、文字の間で途切れない。 | M |
| R9.7 | カーソルが並びの文字にあるとき、カーソルはその文字の区間に、並びの 2 行の高さで描く。並びの最後のセルの右隣の空白にあるときは、最後の文字の区間の右に 1 セルの幅で、並びの 2 行の高さで描く。右隣のセルが空白でない文字なら、カーソルはそのセルに 1 倍で描く。並びが短く切れているときは、右隣のセルが空白でも、カーソルはそのセルに 1 倍で描く。 | G, M |
| R9.8 | カーソルが予約行のある並びの上にあるとき、preedit は並びの倍率で、カーソルの位置から描く。grid の右端に収まらなければ、R4.3 と同じく左にずらす。 | M |
| R9.9 | カーソルが並びの上にあるとき、`firstRectForCharacterRange` は、倍率を掛けた 2 行の高さの矩形を返す。 | M |
| R9.10 | GUI は、`nvim_set_client_info` の `attributes` に `neovim_gui_scale = "1"` を入れる。プラグインは、この属性で、GUI が [spec.md の大きさを変えて描く文字](spec.md#大きさを変えて描く文字-r9) の約束の版 1 に従うと知る。 | G |
| R9.11 | GUI は、印が縮小のセルの文字を、印の倍率で小さく、その文字のセルの中央に描く。縮小のセルは並びに入らない。背景、線、カーソルの矩形は、1 倍のセルと同じに描く。規則は [spec.md の小さく描く文字](spec.md#小さく描く文字-r911) にある。 | G, M |

## R10 画像

| ID | 要件 | 確認 |
|---|---|---|
| R10.1 | GUI は、`nvim_set_client_info` の `attributes` に、`neovim_gui_image = "1"` と、セルの幅と高さのポイント数 `neovim_gui_cell_width` と `neovim_gui_cell_height` を入れる。プラグインは、この属性で、GUI が [spec.md の画像](spec.md#画像-r10) の約束の版 1 に従うと知る。最初の `SetClientInfo` は、起動時のフォントのセルの大きさを持つ。 | G |
| R10.2 | フォントか表示倍率が変わり、セルの幅か高さのポイント数が変わったら、GUI は `SetClientInfo` を送り直す。送り直す `SetClientInfo` も、`neovim_gui_scale` を含むすべての属性を持つ。規則は [spec.md のセルの大きさ](spec.md#セルの大きさ-r101-r102) にある。 | M |
| R10.3 | GUI は、通知 `neovim_gui_image_load` で受け取ったパスのファイルを読む。読み終えたら、User autocmd `NeovimGuiImage` で、画像の自然な大きさのポイント数を返す。読めなければ、エラーを返す。規則は [spec.md の読み込み](spec.md#読み込み-r103-r104-r109-r1011) にある。 | G, M |
| R10.4 | GUI は、通知 `neovim_gui_image_unload` を受け取ったら、その id の画像を手放す。 | G, M |
| R10.5 | GUI は、`hl_attr_define` の `info` にあるグループの名前 `NeovimGuiImage` を、画像の印として読む。規則は [spec.md の画像の印](spec.md#画像の印-r105-r106) にある。 | G |
| R10.6 | GUI は、画像の印の付いたセルの文字列を、空白 1 つと 8 つの結合文字として読む。結合文字は、画像の id、置き場所の中の行と列、置き場所の幅を、112 進の 2 桁ずつで表す。 | G |
| R10.7 | GUI は、画像のセルに、そのセルが受け持つ画像の切れ端を描く。画像は、縦横の比を保ち、置き場所の幅と自然な大きさのうち小さいほうの幅で描く。画像のセルの文字と線は描かない。規則は [spec.md の描き方](spec.md#描き方-r107-r108-r1010) にある。 | M |
| R10.8 | GUI は、画像のテクスチャに mipmap を作り、mip level の中も間も線形に補間して読む。縮めて描いた画像の文字も読める。 | M |
| R10.9 | GUI が描くのは、ImageIO が読める形式の、ファイルの最初の画像だけである。アニメーションの GIF は、最初のフレームで止まる。画像は、EXIF の向きを直して描く。長いほうの辺が 16384 ピクセルより長い画像は、縮めて描く。 | M |
| R10.10 | 画像のセルの文字列が規則に合わないか、GUI が持たない id を指すとき、そのセルは背景だけを描く。 | G, M |
| R10.11 | GUI は、画像を読む間も main スレッドを止めない。画像が大きくても、画面とキー入力は遅れない。 | M |
