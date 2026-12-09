# Marupo

Markdown を PDF / HTML に変換する、Rust 製のデスクトップアプリです。  
WebView やブラウザ、LaTeX などの外部ツールを使わず、単体でプレビューから出力まで完結します。

名前の由来は **Ma**rkdown + **Ru**st + **Po**rtable Document Format です。

## 特徴

- **単体で動く**: Windows は `.exe` 1つ、Linux は AppImage / Flatpak またはネイティブバイナリでそのまま動きます。
- **プレビューそのままの PDF**: 画面プレビューと PDF 出力で同じレイアウト結果を描画しています。
- **テキスト選択・検索できる PDF**: ベクター描画の見た目を保ったまま、文字選択・コピー・検索に対応しています。
- **クリックできる目次としおり**: 自動目次・`[TOC]`・PDF しおり（ブックマーク）から各見出しへジャンプできます。
- **見た目の調整**: フォント、サイズ、行間、タブ幅、太字・斜体・マーカー装飾、見出し、余白を GUI や JSON / CSS で調整できます。
- **単一 HTML 出力**: プレビューと同じスタイルを埋め込んだ HTML ファイルも書き出せます。

## ダウンロード

[Releases](https://github.com/negxkuniklo/Marupo/releases) から環境に合わせて選んでください。  
システムフォントを使う **軽量版** と、デフォルト3書体（`Gen Interface JP` / `しっぽり明朝` / `NOTONOTO`）を内蔵した **フォント内包版** の2種類があります。

### Windows (64-bit)
- `Marupo.exe` — 軽量版（インストール済みのシステムフォントを使用）
- `Marupo-bundled-fonts.exe` — フォント内包版（フォント未導入の環境でもそのまま同じ表示）

### Linux (AppImage / x86_64・インストール不要)
- `Marupo-x86_64.AppImage` — 軽量版
- `Marupo-bundled-fonts-x86_64.AppImage` — フォント内包版

```bash
chmod +x Marupo-bundled-fonts-x86_64.AppImage
./Marupo-bundled-fonts-x86_64.AppImage
```

### Linux (Flatpak / x86_64)
- `Marupo.flatpak` — 軽量版
- `Marupo-bundled-fonts.flatpak` — フォント内包版

```bash
flatpak install --user -y Marupo-bundled-fonts.flatpak
flatpak run io.github.negxkuniklo.Marupo
```

## 対応記法

CommonMark / GFM（表・タスクリスト・取り消し線・脚注）に加えて、以下に対応しています。

- **YAML Frontmatter**: `---` で囲んだメタデータをヘッダーカード／テーブル／非表示から選択
- **目次**: 自動挿入スイッチ、または本文中の `[TOC]`
- **コールアウト**: `> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]`, `[!CAUTION]`
- **ハイライト**: `==マーカー==`
- **数式**: `$E = mc^2$` / `$$...$$`（分数・根号・上下添字・ギリシャ文字など）
- **改ページ**: 見出し2前の自動改ページ、または `<div style="page-break-before:always"></div>`
- **改行・インデント**: Enter 1回の改行と平文のタブ／スペース字下げをデフォルトで反映（CommonMark 厳密改行への切替やタブ幅調整も可能）

## 使い方

### GUI
1. アプリを起動し、`.md` ファイルをウィンドウにドラッグ＆ドロップ（複数タブ対応）。
2. 左パネルでデザインや Markdown を調整（`.json` / `.css` のドロップ読み込みにも対応）。
3. 右上のボタンから PDF または HTML として保存。

### CLI
コマンドラインから直接変換することもできます。

```bash
# PDF / HTML へ変換
Marupo --export input.md output.pdf
Marupo --export input.md output.html

# テーマ (JSON / CSS) を指定して変換
Marupo --export input.md output.pdf --theme theme.json
Marupo --export input.md output.pdf --theme style.css
```

## ビルド

```bash
# 通常ビルド（軽量版）
cargo build --release --locked

# フォント内包版
cargo build --release --locked --features bundled-fonts
```

Linux 向けのパッケージ作成スクリプトは `packaging/` にあります。

- AppImage: `./packaging/appimage/build-appimage.sh`（内包版は `--bundled-fonts` を指定）
- Flatpak: `./packaging/flatpak/build-flatpak.sh`
- ローカルインストール (`~/.local`): `./packaging/linux/install.sh`

## 設定ファイルの場所

「初期値に保存」で保存した設定は以下に置かれます。

- **Windows**: 実行ファイルと同じフォルダの `user_defaults.json`
- **Linux**: `~/.config/marupo/user_defaults.json`
- **Linux (Flatpak)**: `~/.var/app/io.github.negxkuniklo.Marupo/config/marupo/user_defaults.json`

## ライセンス

[MIT License](LICENSE.txt)  
フォント内包版に同梱している 3 書体（Gen Interface JP / Shippori Mincho / NOTONOTO）は SIL Open Font License 1.1 に従います。詳細は `LICENSE.txt` を参照してください。
