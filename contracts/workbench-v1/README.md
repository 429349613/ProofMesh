# 跨仓离线契约草案 v1

[架构提案 #885](https://github.com/ProofMesh-org/ProofMesh/issues/885) 的可执行样例。此目录不参与 Host 启动、数据库迁移或 v3 Worker 调度。只验证元数据和离线事件筛选。服务注册、授权、签名、真实执行、交付入库与回放仍待实现。

## 本地复现

将四个仓库放在同一目录，按 [revisions.txt](revisions.txt) 检出干净的快照。下例从 ProofMesh 根目录运行，使用 Linux、Bash、Git、jq、sha256sum、Rust 1.88+。首次构建由 Cargo 下载锁定依赖。目录中不需要数据库、Lean 环境或平台凭据。

```bash
base=$(mktemp -d)
while read -r revision name; do
  git clone "https://github.com/ProofMesh-org/$name.git" "$base/$name"
  git -C "$base/$name" checkout --detach "$revision"
done < contracts/workbench-v1/revisions.txt
bash contracts/workbench-v1/check.sh "$base"
```

## 关联规则

同一项目 demo 绑定两个独立研究台。bench.json 声明 bench_id、version、work_kinds 和 delivery_kinds。当前清单只描述能力，不赋予权限。两个样例均禁用自动接受。

| 请求字段 | v1 约束与用途 |
| --- | --- |
| schema_version | 固定为 1。CLI 只接收不超过 16 KiB 的单个 JSON 对象，拒绝多余字段 |
| project_id、bench_id、manifest_version | 项目和实际绑定的清单版本。更新清单不能更改在途请求 |
| work_id、work_version、delivery_id | 原始工作版本为正整数。重规划后旧回执只可留档 |
| request_id | 同一调用重试使用相同 ID。将来服务须区分同内容重放和异内容冲突 |
| capability、environment_id | 请求的能力及环境标识。服务端仍需检查实际授权、环境和执行租约 |
| content_sha256 | 64 位小写十六进制。这里只对研究台 ID 的 UTF-8 字节生成演示摘要 |

所有标识为 1 至 128 个 ASCII 字母、数字或 `-_:.`。离线预览原样关联请求并固定返回 `execution=not_run`、`verdict=null`。检查还会拒绝版本 0。

Goldbach 样例是独立的合成事件，不来自上述未执行请求。已接受的 L2 根候选仅进入待核对状态，子项必须被忽略，两者均不提交。正式网关接入需要重新读取权威状态并对账。

## 迁移顺序

1. [725](https://github.com/ProofMesh-org/ProofMesh-Bench-725/issues/1) 验证真实交付和交接恢复。[Lean](https://github.com/ProofMesh-org/ProofMesh-Bench-Lean4/issues/1) 验证拆解与根合并。
2. [Verifier](https://github.com/ProofMesh-org/ProofMesh-Verifier/issues/1) 对拍队列桥接及各执行后端。区分用户租约和执行租约。
3. [Goldbach](https://github.com/ProofMesh-org/ProofMesh-Adapter-Goldbach/issues/1) 回放与补偿测试通过后再讨论正式接入。每个项目同一时刻只允许一个写入方。

升级时同步更新样例与 revisions.txt，并从干净快照重跑检查。
