# 0004 —— 链路的二进制 codec 是 acc（退役 CBOR）

> **语言：** [English](ADR-0004-link-codec-is-acc.md)（主）· [中文](ADR-0004-link-codec-is-acc.zh-CN.md)

**状态：** 已接受（2026-12-25），已落地 —— `encoding.rs`（`Encoding { Json, Acc }`）、`payload.rs`（`encode_acc_value`/`decode_acc_value`/`split_bytes`、`$acc` 标记）、`induction-guest`（`AccReader`/`AccWriter`），`ciborium` 从工作区移除。取代 ADR-0001 中"`json` | `cbor`"那一行 codec 声明。

## 背景

ADR-0001 落地了两种链路 codec：JSON 行与 CBOR 文档（ciborium），不透明字节载荷在 JSON 侧拼作 `{"$cbor": "<base64>"}`，在 CBOR 链路上是真正的 CBOR 字节串。

此后整栈的二进制值格式迁到了 **acc**：fluxen 退役 CBOR 改用 acc（fluxen ADR 0080），okm 存 acc v10 文档，effector 的 payload 是 `acc::Value`，aura 的行是 acc 文档，prism 的 `/ws` 客户端腿是 acc。induction 是最后一个 CBOR 孤岛。

帧本身是 JSON 形状的动态对象树（`serde_json::Value`：null、bool、数字、字符串、数组、字符串键对象）。acc 的 variant 层就是同一个数据模型外加原生字节：没有 tag、没有非文本 map 键、没有超过 i64/u64 的整数、没有不定长项——induction 帧从来没用过这些（这套词汇在 CBOR 出现之前就是 JSON）。

## 决定

**1. `Encoding { Json, Acc }`，拼写 `json` 与 `acc`。** `cbor` 是二进制 codec 的已退役拼写：`Encoding::parse` 与 serde `Deserialize` 把它当 `Acc` 的别名接受（持久化声明与旧 host 写下的 env 继续可用），序列化只写 `acc`。本工作区不再有 CBOR codec。

**2. acc 链路是一帧一个无帧头的 acc variant 值。** 不加版本字节：codec 按链路经 `INDUCTION_ENCODING` 声明（与 JSON 行相同），variant 头部自带 payload 长度，所以连续的值天然分帧——不需要分隔符，也不需要外部长度前缀。guest 的 `AccReader` 在增长缓冲上解码（`Error::Eof` 表示"还需字节"），writer 每帧写一份 `encode_acc_value` 缓冲。

**3. JSON 形状值的转换只有一个落点。** `induction-protocol::payload` 的 `encode_acc_value` / `decode_acc_value` / `split_bytes`：非负整数 → `Uint`，负整数 → `Int`，实数 → `Float`；对象 → 字符串键 map；variant 字节 cell（type nibble 7）在路径处被抽出成 `FrameBytes`（原位留 `null`），`FrameBytes::embed` 为 `Value` 型接缝把 JSON 拼写放回。该转换**刻意**不走 acc 的 serde / JSON text 边界：那条边界把超过 2^53 的整数拼成文本字符串；这里的转换对每个 `u64`/`i64` 都无损。

**4. 不透明载荷标记是 `$acc`。** acc 链路上 `Ctx::emit_bytes` 写原生 variant 字节 cell；JSON 链路上保留 `{"$acc": "<base64>"}`。`$cbor` 不再读也不再写。

**5. `ciborium` 完全离开 induction。** `induction-protocol` 依赖 `acc` 与 `base64`；`induction-guest` 依赖 `acc`；测试与生产使用同一套 acc。

## 后果

- induction、effector、aura、gravity、prism、fluxen、okm 共用一种二进制值格式；栈里不再有第二种二进制 codec（及其依赖）。
- host 侧的 acc 链路落在 host carrier 所在之处（effector 的 `carrier/exec.rs`）；`induction-host` 的 link 保持 JSON 行。任何声明过 `cbor` 的地方（booth encoding、节点语言词表项、持久化 booth 记录）要么经退役拼写讲 acc，要么在同一次切换中迁到 `acc`。
- 帧体积与 CBOR 同一量级（小容器上略小：容器是带长度不带计数）；收益是统一与原生字节，不声称体积优势。
- 仍讲 CBOR 的旧 peer 对 acc 链路会在解码处失败（malformed frame），不会静默成功：两侧一起安装。
