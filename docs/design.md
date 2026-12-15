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
- ISO は SCSI DVD とし、別の SCSI ディスクに disklayer_ram を使う。インストールしてもプロセスを終了すれば消える。親を必要とする VHDX チェーン、暗号化イメージ、ネットワーク上のファイルは対象として検証していない。
- 差分ファイルやセッション台帳は作らない。プロセス強制終了時にも OS がメモリとハンドルを回収する設計。RAM の逼迫、ページファイル、クラッシュダンプへの残存に注意。安全な消去を保証しない。
- 将来のディスク保存は `configure` の下層と最上位層の選択点で扱う。上流 `Guide/src/user_guide/openvmm/snapshots.md` と `openvmm_helpers/src/snapshot` にはファイルバック RAM と manifest.bin、state.bin、memory.bin の保存・復元がある。差分ディスクは別途同じ停止時点で整合させる必要がある。現状は永続状態を作らない。

## 画面と入力

上流の gfx で framebuffer と VMBus の合成ビデオ・キーボード・マウスを構成する。VNC ワーカーは起動せず、未消費の dirty rectangle 通知も生成しない。`src/display.rs` は専用スレッドで FramebufferAccess の View を読み、32 bit DIB を GDI で描画。キースキャンコードと絶対座標 0..32767 を `input_core::InputData` として直接送る。フレームバッファ上限は上流に合わせて 8 MiB。画面全体をウィンドウに伸縮する。特殊キー、DPI、ゲスト側ドライバの対応は実機確認が必要。

## ファームウェア・配布

`Guide/src/reference/devices/firmware/mu_msvm_uefi.md` と Flowey の `cfg_versions.rs` に従い [mu_msvm v26.0.62](https://github.com/microsoft/mu_msvm/releases/tag/v26.0.62) の x64 CLANGPDB 版 FV/MSVM.fd を使用する。上流ローダーと専用 UEFI デバイスに依存するため、他の UEFI との互換性は仮定しない。protoc 27.1 はビルド時のみ。取得物の SHA-256 は build.ps1 に固定した。

OpenVMM は MIT、mu_msvm のルートは BSD-2-Clause-Patent。著作権表示・条件・免責条項を licenses/ に収録する。公開前には Rust 依存、ファームウェアに含まれる Patina 等の第三者ライセンスと追加表示条件を別途確認する。Windows PE、ADK、ゲストイメージの再配布は行わない。上流の EXE リソース情報は残る。Windows での DLL 依存の確定とクリーン環境での実行確認も配布前の課題。
