# 压缩策略（可拔插）

「要不要压、压哪一段」是可拔插的判据，`CompactionStrategy::decide` 回答它；拿到回答之后做的事（折叠视图、写 CompactBoundary、重新估算、硬上限兜底）仍在 core。

## 为什么它要可拔插

**不同 agent 的上下文形状不一样。** coding agent 的上下文大头是工具输出——读文件、跑命令、看 diff，单条很大、条数不多；决策 agent（管家、个人空间）的上下文是长对话、结论与偏好，单条小、条数多。

**所以「什么该丢」的判据不一样。** coding 的过程（工具输出、推理草稿）可以机械折叠掉，压缩线可以低；决策 agent 每一句都带信息，更该整段留着、靠摘要去缩，压缩线该高。摘要该保住的东西也不同：coding 要保住「改了哪些文件」，决策要保住「决定了什么、约束是什么」。这两套判据没法用一组阈值同时表达。

**策略是装配时选好的，不是它自己判断。** 它在 `RuntimeDeps.compaction` 里，由装配处（wem-agent 的 `session_deps::runtime_deps`）填进去：那个 agent 该用哪套判据，装配的人知道；策略本身不需要知道「我是哪种 agent」——它是被选中的那一个。

选择来自 **harness 配置的 `compaction` 键**（结构体字段叫 `HarnessConfig.compaction_strategy`，`wem.json` 里仍写 `compaction`）：`spawn_agent(harness:)` 装配时把名字落到子 agent 自己那份配置上（`AgentConfig.compaction_strategy`，跟着行持久化，休眠唤醒不会悄悄换一份）；装配处按名取实现，名字所在的那份清单在业务侧（`agent/harness.rs` 的 `COMPACTION_STRATEGIES` + `compaction_strategy(name)`）。没写就是 core 的默认 `ThresholdStrategy`。名字只有一份清单：daemon 的配置校验（拒绝未知名）与装配（按名取实现）都从它取，两边不会各记一套。

## 机制留 core，策略只表达偏好

策略的回答是 `CompactionDecision`：

- `Keep` —— 这一步不压；
- `Mask { upto }` —— 宁可机械折叠 `[0..upto)`；
- `Summarize { upto }` —— 把 `[0..upto)` 交给摘要。

`Mask` 只是**偏好**：它不承诺折完够小（策略看不到报文，也算不出折叠后的摘要文本有多大）。core 收到 `Mask` 后自己算 `masking::plan`，`fixed + plan.after_tokens <= summary_target` 才真折，折不动或不够小就把这一步升级成 `Summarize`。摘要闸门（在途 / 压不动上限）与「有没有 provider」同样由 core 判——那些是机制，不该由策略决定。

策略的输入是 `CompactionInput` 的最小集：`used`、`budget`、`compact_threshold`、`already_folded`，以及每条消息的 `EntryInfo { kind, tokens, folded, maskable_tokens }`。不把 `ContextEntry` 整个掏出去——策略要的是「这条多大、是不是已被折过、有没有可丢的过程」，不是消息正文。

**硬上限兜底也在 core。** 策略说 `Keep`，但占用已经超过窗口——这一步不能就这么停：core 记一条 warn，把决定改成 `Summarize`（范围仍是热区之前那一段）；连可压的范围都没有时保持 `Keep`，由上层走装不下的普通失败路径。同样是分工问题：策略可以不知道怎么压，装不下这件事必须有人负责。摘要要同步等还是挂后台，也不是策略能答的——那是「装不装得进窗口」这一事实的推论。

core 自带的默认实现是 `ThresholdStrategy`（压缩线 0.85、热区 15% 且不低于 8k、摘要目标 = 窗口一半），它复刻的就是引入策略之前 `decide` / `unit` 那套判据，行为不变。

## 这条路走到哪了

从依赖到判据的通路是通的：策略名（来自 harness 配置）落在 agent 自己那份配置上，装配处按名取实现放进 `RuntimeDeps.compaction`，`AgentLoop` 组装上下文时把它抄进 `AssembleRequest`，`decide` 拿它问一句，剩下的（实测折叠、写边界、重新估算、兜底）全在 core。今天路上只有一个实现——`ThresholdStrategy`，`COMPACTION_STRATEGIES` 里也只有它一个（校验期就拒掉别的）。第二个实现还没写：等真有第二种 agent 的上下文形状（长对话、结论与偏好的那一类）再写，往清单里加一个名字，这一篇的其余部分不用改。
