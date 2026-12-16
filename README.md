# clausvm

Windows 11 x64 で ISO または VHDX を1回だけ起動する Rust 製の VM プレイヤー。起動ごとに新しいメモリ上の書き込み層を使い、終了すると変更が消えます。ネットワークは明示的に指定したときだけ接続します。

**開発中の CLI 版です。** GitHub Actions で Windows x64 版のビルドと `--help` の実行を確認しました。Windows 11 実機でのゲスト起動は未確認です。信頼できるテスト用イメージを使用してください。設定 GUI、永続化、スナップショットはありません。

## Windows で試す

1. CPU の仮想化支援機能を BIOS/UEFI で有効にします。「Windows の機能」で「Windows ハイパーバイザー プラットフォーム」(`HypervisorPlatform`) を有効にして再起動します。Home / Pro はそれぞれ検証が必要です。
2. [GitHub Actions の Windows x64](https://github.com/sumeshi/clausvm/actions/workflows/windows.yml) で、対象のコミットの成功した実行を開きます。**Artifacts** の **clausvm-windows-x64** をダウンロードし、ZIP 全体を展開します。EXE の隣に `MSVM.fd` が必要です。
3. 展開先で PowerShell を開き、手元のイメージのパスを指定します。

```powershell
.\clausvm.exe --help
.\clausvm.exe C:\images\alpine.iso
.\clausvm.exe C:\images\base.vhdx --cpus 4 --memory 8192 --network
```

ビルドは `main` の更新時（ドキュメントのみの変更を除く）と **Run workflow** からの手動実行時に行います。成果物の保存期間は14日間です。CI では単体・統合テストと ZIP 展開後の `--help` を確認します。ゲストの起動には Windows 11 実機での検証が必要です。

## 起動に失敗したら

書き込み可能なフォルダで、普段の起動コマンドに `--debug` を追加します。配布版 EXE で使えます。

```powershell
.\clausvm.exe --debug .\alpine-standard-3.25.1-x86_64.iso
```

実行したフォルダに `clausvm-<時刻>-<プロセスID>.log` を作り、保存先を画面に表示します。Windows ビルド、WHP 関数の有無、VM 設定、起動の進捗、エラーを記録します。Rust の panic ではバックトレースも記録します。通常のトレースは 16 MiB で打ち切り、致命的なエラーはその後も追記します。ログにはローカルのファイルパスなどが含まれることがあるため、共有前に確認してください。オプションを外すとログファイルは作成しません。

Windows 10 では必要な WHP 関数が揃わない場合があります。[診断ログの見方](docs/testing.md) を参照してください。動作対象は引き続き Windows 11 x64 です。

## ローカルでビルドする

ビルドには Git、PowerShell 7.3 以降、Rust stable MSVC x64 (1.97 以上)、Visual Studio 2022 C++ デスクトップ開発ツール (v143)、Windows 11 SDK 10.0.26100 以降が必要です。短いパスにチェックアウトし、x64 Developer PowerShell から実行します。初回は GitHub と crates.io に接続します。

リポジトリ直下で次を実行します。

```powershell
pwsh -File .\scripts\build.ps1
.\target\portable-debug\clausvm.exe C:\images\alpine.iso
.\target\portable-debug\clausvm.exe C:\images\base.vhdx --cpus 4 --memory 8192 --network
```

既定は 2 vCPU、4096 MiB、NIC なし。ISO は読み取り専用 DVD と空の 32 GiB 仮想ディスク、VHDX は読み取り専用のベースと書き込み可能な差分を接続します。UEFI x64 と Hyper-V 合成デバイスに対応したゲストが必要です。ディスクに書いた分だけ追加のホストメモリを使うため、空き容量に注意してください。

ゲスト OS のシャットダウンで終了します。画面の閉じるボタンまたは Alt+F4 で VM を停止します。こちらはゲストの正常なシャットダウンを待ちません。ゲスト内の再起動では差分を維持し、プロセス終了時に破棄します。

`pwsh -File .\scripts\build.ps1 -Release` で最適化版をビルドします。出力先は `target/portable-release/` と `target/clausvm-release.zip` です。実行時は `clausvm.exe` と `MSVM.fd` を同じフォルダに置きます。ゲスト OS は含みません。配布前の依存 DLL とライセンス確認は未完了です。

- [OpenVMM の調査、構成と制約](docs/design.md)
- [検証手順と実施結果](docs/testing.md)
