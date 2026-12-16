# 検証手順

## 現在の結果

| 項目 | 結果 |
| --- | --- |
| Rust CLI、引数、入力変換 | Linux 上で6件成功 |
| OpenVMM 統合 | Linux 上で5件成功。起動キー指定、別プロセスでのディスク保存と反復復元、構成、ISO 用デバイスと NIC 有無、VHDX の書き込み・再オープン |
| 上流 disk_layered / disklayer_ram | Linux 上で6件 / 17件成功。追加の差分テストで 512 / 4096 B、破損、誤ったベース、上書き拒否を確認 |
| Windows x64 | フロントエンド、openvmm_entry、openvmm_resources、openvmm_hypervisors とテストの型チェック成功 |
| 旧 CLI 版の Windows EXE、配布 ZIP | [Windows x64 CI](https://github.com/sumeshi/clausvm/actions/runs/49633281007) で Rust テスト、OpenVMM 統合テスト、Release ビルド、ZIP 展開、必要ファイルと `--help` の確認、成果物の保存に成功 |
| Windows 11 Home / Pro 実機 | 未検証。CI は Windows Server 2025 ランナーを使用 |
| Alpine / WinPE 起動、実画面・入力、ゲスト I/O、外部通信、強制終了 | 両エディションとも未検証 |

VHDX テストは一時的な 64 MiB の動的イメージを生成し、セクタ 8 を変更して読み戻す。全ハンドルを閉じ、別の差分で再度開いた時に元の値が読めること、各回ともファイル全体が元と一致することを確認する。Linux では Rust の VHDX パーサーを使う。Windows の build.ps1 は同じテストを VHDMP 経由で実行する。構成テストの ISO とファームウェアはダミーで、起動確認は含まない。

## 開発時の確認

リポジトリ直下で実行する。Rust stable、Git、PowerShell 7.3 以降、Linux 側は protoc 27.1 と OpenSSL 開発ファイル、pkg-config、C コンパイラが必要。Linux はテスト用で、配布対象には含まない。

```powershell
cargo fmt --check
rustfmt --edition 2024 --check engine/player.rs engine/snapshot.rs
cargo test --locked
rustup target add x86_64-pc-windows-msvc
cargo clippy --locked --target x86_64-pc-windows-msvc --all-targets -- -D warnings
$engine = & ./scripts/prepare.ps1
Push-Location $engine
$env:PROTOC = (Get-Command protoc).Source
$env:RUST_MIN_STACK = '8388608'
cargo test --locked -p openvmm_entry --lib --features crypto/native player::tests
cargo test --locked -p disklayer_ram -p disk_layered --lib
cargo test --locked -p uidevices --lib keyboard::tests
Pop-Location
```

Linux で Windows 向け Rust 部分だけを確認する場合、上記の環境変数を設定したまま次を実行する。SQLite はこのチェックだけ外部リンク指定にし、MSVC のライブラリアンを必要とする C のビルドを省く。実行ファイルの生成や動作を保証しない。Windows ビルドではこの変数を指定しない。

```powershell
Push-Location $engine
$env:LIBSQLITE3_SYS_USE_PKG_CONFIG = '1'
cargo check --locked --target x86_64-pc-windows-msvc --tests -p openvmm_entry -p openvmm_hypervisors -p openvmm_resources --features crypto/native,openvmm_hypervisors/virt_whp,openvmm_resources/virt_whp,openvmm_resources/net_consomme
Remove-Item Env:LIBSQLITE3_SYS_USE_PKG_CONFIG
Pop-Location
```

## Windows 実機の受け入れ試験

Windows 11 Home と Pro の各 x64 ホストで実施する。OS ビルド、CPU、HypervisorPlatform の状態、権限、イメージの版・SHA-256、実行コマンド、終了コードとログを記録する。管理者 PowerShell で `Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform` を確認。機能がなければ未対応として記録する。ファームウェア設定や再起動が必要な場合は変更後に再実施する。

1. Alpine Linux x86_64 の公式 UEFI 起動対応 ISO を用意し、配布元のハッシュを照合する。WinPE は Microsoft の Windows ADK と Windows PE アドオンを導入した開発機で「展開およびイメージング ツール環境」から次を実行する。出力は開発者の手元にだけ置く。

   ```cmd
   copype amd64 C:\WinPE_amd64
   MakeWinPEMedia /ISO C:\WinPE_amd64 C:\images\winpe.iso
   ```

2. README の手順でビルドする。ISO 2種と、UEFI 起動可能な検証用 VHDX のコピーで次を実施する。通常終了、強制終了の両方を確認する。

   ```powershell
   pwsh -File .\scripts\verify.ps1 -Image C:\images\alpine.iso
   pwsh -File .\scripts\verify.ps1 -Image C:\images\winpe.iso
   pwsh -File .\scripts\verify.ps1 -Image C:\images\base.vhdx
   pwsh -File .\scripts\verify.ps1 -Image C:\images\base.vhdx -ForceStop
   ```

3. ブート画面からシェルへ進む。必要なら「Press any key」の間にキーを押す。文字、矢印、修飾キー、ウィンドウ切替、クリック、ドラッグ、ホイールを確認。テキスト専用 Alpine ではマウス可否を断定せず、WinPE のメモ帳などでも確認する。`--cpus 4 --memory 8192` でゲスト側の CPU 数、利用可能メモリも確認する。
4. Alpine は `lsblk` や `/proc/partitions`、WinPE は `diskpart` の `list disk` と `list volume` で対象を特定する。ISO では空の 32 GiB ディスクだけをゲスト内で初期化・フォーマットし、マウントする。起動 VHDX では既存の書き込み可能なテスト用ボリュームを使う。ホストや WinPE の X:、Alpine の RAM ルートに書かない。対象に目印のファイルを作り、読み戻しとフラッシュを行う。ゲスト再起動では目印が残ることを確認する。
5. 通常終了は Alpine の `poweroff` または WinPE の `wpeutil shutdown`。強制終了はスクリプトの指示で Enter を押す。2回目の起動では目印がなく、ISO の作業ディスクは未初期化であることを確認する。ウィンドウを閉じ、VM プロセスが残らないこと、ベースの排他オープンが可能なことも確認する。スクリプトは終了コードと SHA-256 のみを検査する。異常終了時は書き込み中のプロセス強制終了でも再試験する。
6. NIC 無効時に Alpine の `ip link` / `ip route`、WinPE の `ipconfig /all` で外部 NIC と外部ルートがなく、管理下の外部 HTTP サーバーへ接続できないことを確認する。同じ環境で `-Network` を付け、DHCP と同一宛先への接続が成功することを対照確認する。両方失敗なら通信遮断は未判定。
7. `dumpbin /dependents target\portable-release\pvmm.exe` で依存 DLL を確認し、別のクリーンな PC で ZIP を展開して再試験する。開発ツール、QEMU、Docker、VirtualBox、Hyper-V 管理サービスがない環境で検証する。

## WHP の初期化で停止する場合

`failed to create the prototype partition` → `failed to set extended vm exits` → `-2147024809` は、ゲストが命令を実行する前に Windows が WHP の設定を E_INVALIDARG (0x80070057) で拒否したことを示す。このエラーだけでは拒否されたビットは分からない。

旧ビルド 1ae9ba7 で Alpine ISO 指定時に報告あり。93cab2e 以降では WHP の対応ビットを取得し、GPA fault の最適化に未対応なら要求しない。対応を報告しても同じエラーになった場合、その最適化だけを外して一度再試行する。SynIC / vPCI のオフロードに必要な通知が揃わない場合は OpenVMM のソフトウェア実装を使う。必須の通知を一括で無効にしない。

同じイメージで再試行し、`WHP exits: requested=... supported=...` と、再試行ログの有無、ゲストの起動画面まで進むかを記録する。失敗時には Windows のバージョンと OS ビルド番号（`winver`）、実機か仮想マシン内か、最後のエラーまでのログを添える。CI の `--help` は WHP のパーティション作成を実行しない。

## WHP 関数の読み込みエラーと診断ログ

Windows 10 Home 22H2 (19045.7943) で、旧版 93cab2e が `requested=0x27 supported=0x3ff` の後に `could not load: 127` で停止した。127 は Windows の ERROR_PROC_NOT_FOUND。旧版の api.rs:113 は複数関数の共通マクロ呼び出しなので、欠落した関数名はこの情報だけでは判定できない。

17da4d3 以降では `--debug` を付けて再実行する。確認箇所は次のとおり。

- `pvmm build=` と `Windows OsVersion` でビルドとホストを識別する。OpenVMM 側のバージョン文字列はパッチが変わっても同じ場合がある。
- `WHv...=false` はその関数を取得できなかったという意味。未使用の機能も含むため、最後のエラーと併せて判断する。
- 時計制御の Suspend / Resume が両方揃わなければ明示的な凍結を行わず、最初の仮想 CPU 実行での時計開始に任せる。通知ポートがない場合はソフトウェアのイベント配送を使う。
- `WHvGetVirtualProcessorCpuidOutput` は上流の仮想 CPU 構成に必要。存在しない場合は起動を中止して関数名を報告する。ホストの CPU 情報で代用しない。
- `fatal error` または `panic on` とその前後を確認する。最適化版ではバックトレースにアドレスだけのフレームが含まれる場合がある。プロセスの強制終了時は panic フックが走らない。

手動確認には書き込み可能な空のフォルダで `pvmm.exe --debug missing.iso` を実行する。ファイル不在のエラーと終了コード 1、診断ファイル1件を確認する。続いて実在する ISO で再試行する。前者の検査だけではパーティション作成やゲスト起動の成功は分からない。

## GUI とディスク保存の実機確認（未実施）

Windows 11 と Rust MSVC 環境で `cargo run --locked --example launcher` を実行すると、OpenVMM をビルドせずにサンプルデータで画面を確認できる。ゲストは起動せず、履歴にも書き込まない。グラフで分岐の選択、ドラッグ、ホイールでの拡縮を試す。

1. Windows 11 で配布版 EXE をダブルクリックする。2枚のイメージを開き、色の丸をクリックして別々の色に変更する。ネットワークをオンにしてからイメージを切り替え、オフに戻ることを確認する。再起動後も色と CPU・メモリが残り、ネットワークがオフであることを確認する。表示倍率 100% と 150% で文字切れ、Tab 移動、ISO のドロップ、メモリと CPU の変更、ネットワーク初期オフ、キャンセルを確認する。Actions のウィンドウ開閉テストでは描画やゲスト起動は検証しない。
2. Alpine ISO の SHA-256 を記録し、新しい保存先 A.pvmm を指定して起動。ゲストで `cat /proc/partitions` と `mount` を確認する。検証用の空の追加ディスクだけを対象に、上記のディスク試験と同様にマーカーを書いて同期し、`poweroff` する。Live OS のルートは保存対象外。
3. 同じ ISO と A を指定し、マーカーを確認。値を変えてゲスト画面を閉じ、A の SHA-256 が不変であることと、再度 A から起動すると元の値が読めることを確認する。
4. A から復元して新しい保存先 B に別の値を保存する。A と B が独立し、復元指定なしでは両方の値が消えていることを確認する。別の ISO、破損した A のコピー、既存の保存先ではエラーになることも確認する。
5. 単体のテスト用 VHDX でもゲストファイルの変更で繰り返し、各試験後にベースの SHA-256 を照合する。保存先を指定して強制終了した場合のファイル有無、保存中の強制終了時の一時ファイルも記録する。

## Windows DVD の起動キー

旧 CLI の Windows11_Client_x64_en-us_26300_9457.iso で「Press any key」が残った。キーボードのプロトコル確立は約 0.8 秒、UEFI の起動失敗は約 4.5 秒、アプリ停止は約 30 秒。画面が残っていても入力受付中とは限らない。mu_msvm v26.0.62 の DeviceBootManagerLib.c では FilterOnlyMedia の対象に対する EfiBootManagerBoot の結果を返すため、HDD というログ表記だけでは DVD を除外できない。

1. 同じ ISO で `--debug` のみで起動する。キー待ちの間にスペースを押す。`console ready` の focused、`synthetic keyboard input active`、`console received first key press`、`first key press written to VMBus` と UEFI の結果の順序を確認する。
2. ウィンドウを閉じ、`--debug --boot-key-ms 1500` で起動し、手動入力をせず待つ。自動入力の場合はホスト側のキー受信ログの代わりに `sending one ISO boot key` が出る。キーボード有効化前なら遅延を増やす。起動失敗後なら遅延を減らす。
3. VMBus 送信完了はファームウェアによる受理を保証しない。Windows セットアップの表示と、その後の手入力を別々に確認する。Linux の uidevices テスト4件では仮想チャネルでスペースの make / break を含む送受信を確認した。Windows 実機での効果は未検証。

### Windows ISO での ConIn 検証

696dcb8 の Windows 11 Client x64 26300.9457 ISO の報告では、500 ms と 2000 ms の両方でキー送信完了後にタイムアウトした。2000 ms の試行でキーボード有効化は 0.827 秒、VMBus 書き込みは 2.359 秒、起動失敗は 4.459 秒。UEFI の診断行はまとめて出力される。ログの出力時刻だけでゲスト内のイベント順序を判断しない。

同じビルドの EXE と MSVM.fd を組み合わせ、同じ ISO で次のコマンドを試す。

```powershell
.\pvmm.exe --debug --boot-key-ms 2000 ..\Windows11_Client_x64_en-us_26300_9457.iso
```

- 初期設定の `seeding guest UEFI ConIn with VMBus keyboard` を確認する。従来の `Handles with gEfiVmbusProtocolGuid not found` は初期列挙のため引き続き出る可能性がある。
- `guest UEFI ConIn write request` が出たら keyboard の真偽を確認する。false はその書き込み要求に既知のキーボードパスが含まれないことを示す。要求が成功したか、入力が読めたかは別途確認が必要。
- Windows セットアップまで進んだら Tab でフォーカスが移動するか確認し、インストールせず終了する。次に自動送信を外して手入力でも試し、Alpine ISO のログインにも影響がないか確認する。

Linux で `cargo test --locked -p firmware_uefi --features crypto/native,pvmm-console --lib` の48件が成功。実機での入力と起動は未検証。
