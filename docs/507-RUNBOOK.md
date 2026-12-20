# #507 积分系统上线操作手册（运维自助）

> 所有步骤都是配置 / SQL，不需要改代码。按顺序执行。占位符用 `<...>` 标注。
> 三个开关默认全关；不开任何开关时整条链路静默，不会写任何数据。

> **Cutover-2B 状态（#1017，#1034 起）**：`pm-host` 不再运行 `proofmesh.report` 上报循环、接受状态轮询与保底积分摄入（`ingest_floor_credits`）。下文 §1 的 `goldbach_report_enabled` 与 §2 的 `proofmesh_receiver_url`、`proofmesh_report_signer_uid` 在主仓已无运行时读取方（`pm_data::goldbach_report` 的读取函数暂留至 Slice 2），设置后不会触发任何外发。对外上报改由独立 Goldbach 适配器按其自身环境变量执行，见 [ProofMesh-Adapter-Goldbach 停服切换与回滚操作单](https://github.com/ProofMesh-org/ProofMesh-Adapter-Goldbach/blob/dev/docs/CUTOVER_AND_ROLLBACK.md)。据该操作单，主仓目前没有供适配器回写 `internal_score_events` 的公开接口，因此 §6 中的本地 `problem_pass` / `reversal` 账本行在补齐该契约前不会由适配器写回主仓。

## 0. 前置条件

- ProofMesh 侧已合入 #736/#742/#743/#746（或等价的 dev）。
- 主站侧已合入 goldbach-web #345（接收端），且主站可被 ProofMesh 以 HTTPS 访问。
- 两端时钟同步（签名窗口 ±300 秒）。

## 1. 打开三个开关（runtime_settings 行，值为 JSON）

```sql
-- 账本写开关
INSERT INTO runtime_settings(name,value,version) VALUES('internal_score_ledger','{"enabled":true}',1)
  ON CONFLICT(name) DO UPDATE SET value=excluded.value, version=runtime_settings.version+1;
-- 过题分冻结开关
INSERT INTO runtime_settings(name,value,version) VALUES('problem_pass_hook_enabled','{"enabled":true}',1)
  ON CONFLICT(name) DO UPDATE SET value=excluded.value, version=runtime_settings.version+1;
-- 对外发送开关
INSERT INTO runtime_settings(name,value,version) VALUES('goldbach_report_enabled','{"enabled":true}',1)
  ON CONFLICT(name) DO UPDATE SET value=excluded.value, version=runtime_settings.version+1;
```

关任意一个即停对应环节：关 `internal_score_ledger` 停本地入账；关
`problem_pass_hook_enabled` 停冻结；关 `goldbach_report_enabled` 停对外发送。

## 2. 配主站地址与签名身份（runtime_settings 行，值为原始字符串）

```sql
INSERT INTO runtime_settings(name,value,version) VALUES('proofmesh_receiver_url','https://<main-site>',1)
  ON CONFLICT(name) DO UPDATE SET value=excluded.value, version=runtime_settings.version+1;
INSERT INTO runtime_settings(name,value,version) VALUES('proofmesh_report_signer_uid','<github-uid>',1)
  ON CONFLICT(name) DO UPDATE SET value=excluded.value, version=runtime_settings.version+1;
```

`proofmesh_receiver_url` 必须是 HTTPS 源（无 userinfo/query/fragment/非根路径）；
仅字面 loopback 允许 http（测试用）。

## 3. 配签名密钥与轮询器环境变量（独立 Goldbach 适配器进程环境）

> **Cutover-2B 说明（#1017）**：`pm-host` 本身不再读取 `PROOFMESH_REPORT_SECRET` 与 `PROOFMESH_RUST_GOLDBACH_*`，也不再在进程内运行上报或接受状态轮询循环（切流时请从 `/etc/proofmesh/pm-host.env` 清理上述已退役变量）。外联上报、状态轮询与（若由适配器接管的）`ingest_floor_credits` 保底积分摄入统一配置在独立适配器进程环境中：

```
PROOFMESH_REPORT_SECRET=<与主站一致的共享密钥>
PROOFMESH_REPORT_SIGNER_UID=<github-uid>
PROOFMESH_RUST_GOLDBACH_STATE_DIR=<绝对路径，含各任务 checkout 与租约标记>
PROOFMESH_RUST_GOLDBACH_CLI=<绝对路径，官方 status CLI>
GOLDBACH_SITE=https://<main-site>
```

以上为适配器 `src/config.rs`（`dev` 分支）读取的部分键，完整清单以适配器操作单为准。适配器从环境变量 `PROOFMESH_REPORT_SIGNER_UID` 读取签名身份，不读取 §2 的 `runtime_settings` 行；它也不读取已退役的 `PROOFMESH_RUST_GOLDBACH_ACCEPT_INTERVAL_SECS`，守护进程轮询间隔由 `PROOFMESH_ADAPTER_DAEMON_INTERVAL_SECS` 控制。

上述参数仅用于独立 Goldbach 适配器；`pm-host` 只保留通用的 `internal_score_events` 账本与只读配置，切流前须确认 `ProofMesh-Adapter-Goldbach#6/#7` 已完成保底积分摄入与上报验收。

## 4. 主站侧登记签名密钥

```
# 单库
python -m deploy.proofmesh_receiver provision-key --uid <github-uid>
# 三库/PG
python -m deploy.proofmesh_receiver --environment <env> provision-key --uid <github-uid>
```

密钥只打印一次，妥善保存；轮换会作废旧密钥。

## 5. DBA 执行角色隔离脚本（可选但建议）

```
psql "<owner-dsn>" -v schema=<schema> -v runtime=<runtime-role> -v owner=<owner-role> \
  -f docs/sql/507-internal-score-ledger-roles.sql
```

运行角色对 `internal_score_events` 只保留 SELECT/INSERT；触发器级 append-only 仍是第二道防线。

## 6. 验证

- 提交一题并被主站 ACCEPT 后，本地 `internal_score_events` 应出现 `problem_pass` 行，
  主站 `point_adjustments` 应出现对应 UID 的整点行，两边金额一致。
- 回滚：主站 `reverse --desk <desk> --submission-id <id>` 追加负数行；本地追加 `reversal` 行。
- 排查：查 `runtime_settings` 中 `goldbach_points:batch:`、`problem_pass_staging`、
  `goldbach_auto_import_state`；日志 target 为 `proofmesh.report` / `goldbach.sync`。
- Cutover-2B 之后上述本地账本行与 `proofmesh.report` 日志不再由 `pm-host` 产生，验证与排查改在独立适配器侧进行（见文首说明）。
