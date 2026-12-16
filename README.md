# PVMM — Portable VMM

Windows 11 x64 で ISO または VHDX を1回だけ起動する Rust 製の VM プレイヤー。起動ごとに新しいメモリ上の書き込み層を使い、通常は終了すると変更が消えます。ネットワークは明示的に指定したときだけ接続します。

**開発中の Windows 11 向けプレイヤーです。** 信頼できるテスト用イメージを使用してください。悪意のあるゲストに対する隔離の強度は未評価です。

## Windows で試す

1. CPU の仮想化支援機能を BIOS/UEFI で有効にします。「Windows の機能」で「Windows ハイパーバイザー プラットフォーム」(`HypervisorPlatform`) を有効にして再起動します。Home / Pro はそれぞれ検証が必要です。
2. [GitHub Actions の Windows x64](https://github.com/sumeshi/clausvm/actions/workflows/windows.yml) で、対象のコミットの成功した実行を開きます。**Artifacts** の **pvmm-windows-x64** をダウンロードし、ZIP 全体を展開します。EXE の隣に `MSVM.fd` が必要です。
3. `pvmm.exe` をダブルクリックし、ISO / VHDX をウィンドウにドロップするか選択します。CPU・メモリを調整し、**起動** を押します。ネットワークは初期状態でオフです。Tab / Shift+Tab で移動、Space / Enter で選択、Esc でランチャーを閉じられます。
4. ゲスト内からシャットダウンするか、ゲスト画面の × で停止します。通常は変更をすべて破棄します。

## ランチャー

左の一覧でイメージを切り替えます。名前の横の丸をクリックすると、識別用の色を10色から選べます。イメージと保存点のパス、分岐、色、CPU、メモリの設定は `%LOCALAPPDATA%\PVMM\launcher.json` に記録します。一覧や履歴から外してもファイルは残ります。ネットワークは起動時とイメージ切り替え時にオフに戻ります。

## ディスクのスナップショット

保存形式は `.pvmm` です。改名前の保存ファイルとの互換性はありません。

- **保存**　起動前に「＋ 作成」で新しい `.pvmm` ファイル名を指定します。ゲスト内からシャットダウンするとディスク差分を保存します。ゲスト画面の ×、Alt+F4、強制終了では保存しません。既存ファイルは上書きできません。
- **復元**　同じ ISO / VHDX を選び、グラフ上の保存点を選択して「復元して起動」を押します。変更は RAM 内だけに反映されます。別名の保存先も指定すれば、復元元を保持したまま別の時点を残せます。外部の保存ファイルは「開く」で追加できます。初期状態に戻すには「ベースイメージ」を選びます。
- **保存範囲**　ゲストは毎回コールドブートします。メモリ、CPU、デバイス、UEFI 設定は保存しません。ISO 起動時の対象は追加の 32 GiB ディスクです。Live OS の RAM 上のファイルは残りません。ISO も再接続されます。

起動前にイメージ全体の SHA-256 を計算するため、保存・復元を選ぶと大きなイメージでは時間がかかります。保存ファイルは暗号化されません。内容を信頼できるファイルだけを使用してください。復元には差分全体を展開するホスト RAM が必要です。

## PowerShell から起動

```powershell
.\pvmm.exe --help
.\pvmm.exe C:\images\alpine.iso
.\pvmm.exe C:\images\base.vhdx --cpus 4 --memory 8192 --network
.\pvmm.exe C:\images\base.vhdx --save .\clean.pvmm
.\pvmm.exe C:\images\base.vhdx --restore .\clean.pvmm
.\pvmm.exe C:\images\base.vhdx --restore .\clean.pvmm --save .\next.pvmm
```

ビルドは `main` の更新時（ドキュメントのみの変更を除く）と **Run workflow** からの手動実行時に行います。成果物の保存期間は14日間です。CI では単体・統合テストと ZIP 展開後のランチャー開閉と `--help` を確認します。ゲストの起動には Windows 11 実機での検証が必要です。

## Windows ISO で「Press any key」が残る場合

ゲスト画面は VM の実行開始前に開きます。通常は画面を選択してキーを押します。反応がなければ一度ウィンドウを閉じ、PowerShell で次のように起動します。

```powershell
.\pvmm.exe --debug --boot-key-ms 1500 .\Windows11.iso
```

ISO 専用のオプションです。VM の再開処理が戻ってから指定したミリ秒（100〜5000）後に、ゲストだけにスペースの押下と解放を1回送ります。画面の検出はしません。タイミングによっては入力が捨てられたり、別のゲスト画面に届いたりするため、キー待ちがあるイメージでのみ使ってください。省略時は自動入力しません。

## 起動に失敗したら

書き込み可能なフォルダで、普段の起動コマンドに `--debug` を追加します。配布版 EXE で使えます。

```powershell
.\pvmm.exe --debug .\alpine-standard-3.25.1-x86_64.iso
```

実行したフォルダに `pvmm-<時刻>-<プロセスID>.log` を作り、保存先を画面に表示します。Windows ビルド、WHP 関数の有無、VM 設定、起動の進捗、エラーを記録します。Rust の panic ではバックトレースも記録します。通常のトレースは 16 MiB で打ち切り、致命的なエラーはその後も追記します。ログにはローカルのファイルパスなどが含まれることがあるため、共有前に確認してください。オプションを外すとログファイルは作成しません。

Windows 10 では必要な WHP 関数が揃わない場合があります。[診断ログの見方](docs/testing.md) を参照してください。動作対象は引き続き Windows 11 x64 です。

## ローカルでビルドする

ビルドには Git、PowerShell 7.3 以降、Rust stable MSVC x64 (1.97 以上)、Visual Studio 2022 C++ デスクトップ開発ツール (v143)、Windows 11 SDK 10.0.26100 以降が必要です。短いパスにチェックアウトし、x64 Developer PowerShell から実行します。初回は GitHub と crates.io に接続します。

リポジトリ直下で次を実行します。

```powershell
pwsh -File .\scripts\build.ps1
.\target\portable-debug\pvmm.exe C:\images\alpine.iso
.\target\portable-debug\pvmm.exe C:\images\base.vhdx --cpus 4 --memory 8192 --network
```

既定は 2 vCPU、4096 MiB、NIC なし。ISO は読み取り専用 DVD と空の 32 GiB 仮想ディスク、VHDX は読み取り専用のベースと書き込み可能な差分を接続します。UEFI x64 と Hyper-V 合成デバイスに対応したゲストが必要です。ディスクに書いた分だけ追加のホストメモリを使うため、空き容量に注意してください。

ゲスト OS のシャットダウンで終了します。画面の閉じるボタンまたは Alt+F4 で VM を停止します。こちらはゲストの正常なシャットダウンを待ちません。ゲスト内の再起動では差分を維持し、プロセス終了時に破棄します。

`pwsh -File .\scripts\build.ps1 -Release` で最適化版をビルドします。出力先は `target/portable-release/` と `target/pvmm-release.zip` です。実行時は `pvmm.exe` と `MSVM.fd` を同じフォルダに置きます。ゲスト OS は含みません。配布前の依存 DLL とライセンス確認は未完了です。

- [OpenVMM の調査、構成と制約](docs/design.md)
- [検証手順と実施結果](docs/testing.md)
