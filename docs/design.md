# 設計メモ

## 上流との境界

調査時の [OpenVMM main 04288cf](https://github.com/microsoft/openvmm/tree/04288cfe6546dc8ebe22f7042e590a48ca8b0531) を固定。以下のパスはそのリビジョンを基準とする。

- `openvmm/openvmm/src/main.rs` はリソースとハイパーバイザーの登録をリンクし、`openvmm_entry::openvmm_main` に制御を渡す。上流のメイン、ビルドスクリプト、リンク設定を維持する。実行時に外部 CLI や子プロセスを起動しない。
- `scripts/prepare.ps1` が生成専用の `target/ov-*` へ取得し、`engine/openvmm.patch` を適用。ルートの Rust crate を path 依存、`engine/player.rs` を `openvmm_entry` 内のモジュールとして組み込む。生成物を直接編集しない。更新時は SHA、パッチ、上流 Cargo.lock、ファームウェアのバージョンとチェックサムを合わせて見直す。
- 上流の構成生成関数、Options の一部、VmController は内部 API。独自にデバイスツリーを再構築するコストを避け、`openvmm_entry/src/{cli_args,lib,storage_builder,vm_controller}.rs` を利用する。固定オプションから構成を作り、イメージとファームウェアは PathBuf のまま渡す。パス中のカンマやセミコロンはディスク指定として解釈されない。ユーザーに上流の任意引数や REPL を公開しない。
- 上流の既定 feature を外し、`virt_whp,net_consomme` を指定。WHP のみを選択し、`openvmm_hypervisors/src/whp.rs` の利用可否判定に従う。Windows 11 x64 の Home / Pro とも Windows 機能の有無、CPU、ファームウェア、OS ビルド、VHDMP の権限を実機確認する必要がある。エディション名だけでは判定できない。Hyper-V マネージャーや VMMS の管理 API は使用しない。
- `--network` のみ `netvsp` と `net_consomme` によるユーザーモード NAT を追加。転送ポート、共有フォルダ、クリップボード、USB、ホストディスクは設定しない。上流の VMBus 統合デバイス（時刻同期、KVP、停止）は残る。NAT 有効時のホストや LAN への到達を制限する機能はない。単一プロセスの PoC であり、悪意あるゲストに対する安全性は未評価。

## セッションとディスク

`VmmMesh::new(..., true)` を使い、1プロセス内に1台の VM を作成する。上流が構成生成、VM ワーカー起動、Resume を行う。ウィンドウ終了時は Quit を送り、停止イベントを待つ。ゲスト終了時は ExitRequested を受けてプロセスを終了する。トリプルフォールトはエラーとする。

- `openvmm_entry/src/lib.rs::disk_open_inner` の MemoryDiff は RamDiskLayerHandle を先頭に追加し、下層を read_only=true で開く。disk_layered は write_through=false。Windows の VHDX は `openvmm_helpers/src/disk.rs` → `disk_vhdmp` → OpenVirtualDisk の ReadOnly 指定を使う。大文字の .VHDX が raw 扱いにならないよう拡張子判定を変更した。
- ISO は SCSI DVD とし、別の SCSI ディスクに disklayer_ram を使う。明示的な保存をしない限り終了時に消える。親を必要とする VHDX チェーン、暗号化イメージ、ネットワーク上のファイルは対象として検証していない。
- 通常起動では差分ファイルやセッション台帳は作らない。プロセス強制終了時にも OS がメモリとハンドルを回収する設計。RAM の逼迫、ページファイル、クラッシュダンプへの残存に注意。安全な消去を保証しない。

### ディスク保存

保存・復元を選んだ場合のみ、`SnapshotRamHandle` が同じ RAM 層を生成し、プロセス内の単一セッションに登録する。`engine/snapshot.rs` は prepare.ps1 が disklayer_ram に組み込む。ベースを Windows の読み取り共有で開いたまま SHA-256 を取得する。VHDX は単体のみを対象とし、親チェーンは検証しない。復元は新しい RAM 層に取り込む。Win32 ランチャーと CLI は同じ Launch を使う。

`PVMMDS01` 形式は 8 バイトの識別子、ベースの SHA-256、セクター長 (u32)、総セクター数・zero_after・記録数 (各 u64)、昇順のセクター番号 (u64) とデータの組、末尾にそれまでの SHA-256 を持つ。整数はリトルエンディアン。チェックサムは破損検出用で、改ざん防止や署名の機能はない。

上流が PowerOff または Hibernate を終了コード 0 に変換したときだけ RAM 層を読み取りロックし、保存先と同じフォルダーの一時ファイルに書く。同期後に persist_noclobber で公開する。強制終了が書き込みと重なると未完成の一時ファイルが残り得る。保存失敗後にセッションを取り戻す機能はない。

上流の `Guide/src/user_guide/openvmm/snapshots.md` によると VM 全体の復元では memory.bin が書き換わる。将来の完全な再開には、メモリのコピーオンライトと同じ停止時点のディスク、デバイス構成の照合が必要。今回の形式はディスク専用。

## 画面と入力

上流の gfx で framebuffer と VMBus の合成ビデオ・キーボード・マウスを構成する。VNC ワーカーは起動せず、未消費の dirty rectangle 通知も生成しない。`src/display.rs` は専用スレッドで FramebufferAccess の View を読み、32 bit DIB を GDI で描画。キースキャンコードと絶対座標 0..32767 を `input_core::InputData` として直接送る。フレームバッファ上限は上流に合わせて 8 MiB。画面全体をウィンドウに伸縮する。特殊キー、DPI、ゲスト側ドライバの対応は実機確認が必要。

## ファームウェア・配布

`Guide/src/reference/devices/firmware/mu_msvm_uefi.md` と Flowey の `cfg_versions.rs` に従い [mu_msvm v26.0.62](https://github.com/microsoft/mu_msvm/releases/tag/v26.0.62) の x64 CLANGPDB 版 FV/MSVM.fd を使用する。上流ローダーと専用 UEFI デバイスに依存するため、他の UEFI との互換性は仮定しない。protoc 27.1 はビルド時のみ。取得物の SHA-256 は build.ps1 に固定した。

OpenVMM は MIT、mu_msvm のルートは BSD-2-Clause-Patent。著作権表示・条件・免責条項を licenses/ に収録する。公開前には Rust 依存、ファームウェアに含まれる Patina 等の第三者ライセンスと追加表示条件を別途確認する。Windows PE、ADK、ゲストイメージの再配布は行わない。上流の EXE リソース情報は残る。Windows での DLL 依存の確定とクリーン環境での実行確認も配布前の課題。

### UEFI のキーボード入力

同梱の [mu_msvm v26.0.62](https://github.com/microsoft/mu_msvm/tree/v26.0.62/MsvmPkg) の DeviceBootManagerLib.c では、DeviceBootManagerBeforeConsole が VMBus 子デバイスの列挙に失敗すると、キーボードのパスを渡す前に戻る。DeviceBootManagerAfterConsole でも VMBus を接続するため、後から合成キーボードの通信が始まることはある。MU_BASECORE の ConPlatformDxe は ConIn に一致するデバイスをコンソール入力として登録する。通信確立だけではこの登録を確認できない。

OpenVMM の firmware_uefi に pvmm-console feature を追加し、PVMM の openvmm_resources から有効化する。空のゲスト NVRAM を初期化するときに、明示された ConIn がなければ合成キーボードのデバイスパスを1件設定する。ホスト UEFI や MSVM.fd、ISO は変更しない。起動キーの自動送信は引き続き明示指定時のみ。

パスの定義は MsvmPkg/VmbusDxe の VmbusRoot.c、VmbusP.h、VmbusChannel.c に合わせる。24 バイトの ACPI 拡張 HID ノード、52 バイトのベンダーノード、4 バイトの終端で構成する。GUID は OpenVMM の uefi_specs と hyperv_keyboard_protocol から取得する。ファームウェア更新時にはルートの HID・CID 文字列と長さを再照合すること。特に mu_msvm の変更 e00e132 以降はこの定義が異なる。

## ランチャーの履歴

Win32 と GDI で左のイメージ一覧、設定、分岐グラフを描画する。保存点の親は表示用の情報で、各差分は元イメージと組み合わせて単独で復元できる。履歴から親を外すと、子は一段上に接続する。新規の保存点はディスク保存が成功してから履歴に追加する。

履歴はユーザー単位で、ランチャー表示中と保存完了時の更新中はロックする。別のランチャーが開いていて保存点を履歴に追加できない場合、保存済みファイルのパスを通知する。同じベースを選び「開く」で再登録できる。
