//! User-facing activity names for the session's event journal.
use fastvibe_core::{
    AgentEvent,
    harness::{model::Change, protocol::*},
};

pub fn event_label(event: &AgentEvent) -> &'static str {
    match event {
        AgentEvent::SteerResult { outcome, .. } => match outcome {
            fastvibe_core::harness::SteerOutcome::Accepted => "运行中收到跟进消息",
            fastvibe_core::harness::SteerOutcome::NextTurn => "跟进消息已排队",
            fastvibe_core::harness::SteerOutcome::Rejected(_) => "跟进消息未送达",
        },
        AgentEvent::Protocol(wire) => wire_label(wire),
        AgentEvent::Normalized(e) => match &e.change {
            Change::Session { .. } => "会话已连接",
            Change::FormPageCompleted { .. } => "外部页面操作已完成",
            Change::TurnEnd(_) => "本轮输出结束",
            Change::Message(_) => "消息已更新",
            Change::TextDelta { .. } => "收到消息片段",
            Change::Tool(_) => "工具执行更新",
            Change::ToolSummary { .. } => "工具执行摘要",
            Change::Task(_) => "任务更新",
            Change::Plan(_) => "计划更新",
            Change::Usage(_) => "用量更新",
            Change::PromptCache(_) => "提示缓存更新",
            Change::OutputSpeed(_) => "输出速度更新",
            Change::Interaction(_) => "请求更新",
            Change::InteractionReply { .. } => "已发送回答",
            Change::InteractionResolved { .. } => "请求已处理",
            Change::Diff { .. } => "文件变更",
            Change::Activity(_) => "执行进度",
            Change::Git(_) => "Git 活动",
            Change::Compaction(_) => "上下文整理",
            Change::RateLimits(_) => "额度更新",
            Change::Configuration { .. } => "配置更新",
            Change::Notice { retry: Some(_), .. } => "自动重试",
            Change::Notice { .. } | Change::NoticeText { .. } => "运行提示",
            Change::State { .. } => "运行状态更新",
            Change::Settled { .. } => "运行结束",
        },
        AgentEvent::RequestOpened(_)
        | AgentEvent::PermissionRequest { .. }
        | AgentEvent::QuestionRequest { .. } => "收到请求",
        AgentEvent::RequestResolved { .. } => "请求已处理",
        AgentEvent::SessionEdit(_) => "会话设置更新",
        AgentEvent::SessionReady(_) => "会话已连接",
        AgentEvent::Configuration { .. } => "配置更新",
        AgentEvent::StateChanged { .. } => "运行状态更新",
        AgentEvent::MessageUpsert { .. } | AgentEvent::Content { .. } => "消息已更新",
        AgentEvent::ToolCallUpsert { .. } => "工具执行更新",
        AgentEvent::PlanUpsert { .. } | AgentEvent::PlanText { .. } => "计划更新",
        AgentEvent::Usage { .. } => "用量更新",
        AgentEvent::Notice { retry: Some(_), .. } => "自动重试",
        AgentEvent::Notice { .. } => "运行提示",
        AgentEvent::Compaction { .. } => "上下文整理",
        AgentEvent::TurnCompleted { .. } => "本轮输出结束",
        AgentEvent::Finished { .. } => "运行结束",
    }
}

fn wire_label(wire: &ProtocolEvent) -> &'static str {
    use ClaudeMessageKind as C;
    use CodexNotification as N;
    match &wire.kind {
        WireEventKind::CodexRequest(CodexRequest::McpServerElicitationRequest) => "请求补充信息",
        WireEventKind::CodexRequest(CodexRequest::ItemToolRequestUserInput) => "收到交互请求",
        WireEventKind::CodexRequest(
            CodexRequest::ExecCommandApproval
            | CodexRequest::ApplyPatchApproval
            | CodexRequest::ItemCommandExecutionRequestApproval
            | CodexRequest::ItemPermissionsRequestApproval
            | CodexRequest::ItemFileChangeRequestApproval,
        ) => "收到审批请求",
        WireEventKind::CodexRequest(_) => "收到服务请求",
        WireEventKind::CodexResponse => "收到响应",
        WireEventKind::Invalid => "扩展事件",
        WireEventKind::CodexNotification(kind) => match kind {
            N::ThreadStarted => "会话已连接",
            N::ThreadStatusChanged | N::ThreadReadStateChanged => "会话状态更新",
            N::ThreadArchived => "会话已归档",
            N::ThreadDeleted => "会话已删除",
            N::ThreadUnarchived | N::ThreadReverted => "会话已恢复",
            N::ThreadClosed => "会话已关闭",
            N::SkillsChanged | N::AppListUpdated => "可用能力更新",
            N::ThreadNameUpdated | N::ThreadSectionChanged | N::ThreadSettingsUpdated => {
                "会话信息更新"
            }
            N::ThreadAttachmentUpdated => "附件更新",
            N::ThreadGoalUpdated | N::ThreadGoalCleared => "目标更新",
            N::ThreadPredictionUpdated => "建议更新",
            N::ThreadQueueChanged => "消息队列更新",
            N::ProjectChanged | N::ThreadProjectUpdated => "项目更新",
            N::ThreadEnvironmentConnected | N::ThreadEnvironmentDisconnected => "运行环境连接更新",
            N::ThreadTokenUsageUpdated => "用量更新",
            N::TurnStarted => "开始本轮运行",
            N::TurnCompleted => "本轮输出结束",
            N::HookStarted | N::HookCompleted => "执行进度",
            N::TurnDiffUpdated
            | N::ItemFileChangePatchUpdated
            | N::ItemFileChangeOutputDelta
            | N::FsChanged => "文件变更",
            N::TurnPlanUpdated | N::ItemPlanDelta => "计划更新",
            N::ItemStarted | N::ItemCompleted => match &wire.item_kind {
                Some(CodexItemKind::AgentMessage | CodexItemKind::UserMessage) => "消息已更新",
                Some(CodexItemKind::Reasoning) => "思考过程更新",
                Some(CodexItemKind::ContextCompaction) => "上下文整理",
                Some(CodexItemKind::SubAgentActivity | CodexItemKind::CollabAgentToolCall) => {
                    "任务更新"
                }
                Some(CodexItemKind::Plan) => "计划更新",
                Some(CodexItemKind::FileChange) => "文件变更",
                Some(
                    CodexItemKind::CommandExecution
                    | CodexItemKind::McpToolCall
                    | CodexItemKind::DynamicToolCall
                    | CodexItemKind::FunctionCallOutput
                    | CodexItemKind::WebSearch
                    | CodexItemKind::ImageView
                    | CodexItemKind::ImageGeneration,
                ) => "工具执行更新",
                _ => "执行步骤更新",
            },
            N::ItemAutoApprovalReviewStarted
            | N::ItemAutoApprovalReviewCompleted
            | N::AutoApprovalReviewStrictReviewRequired => "审批进度更新",
            N::RawResponseItemCompleted | N::RawResponseCompleted => "输出已接收",
            N::ItemAgentMessageDelta => "收到消息片段",
            N::ProcessOutputDelta
            | N::CommandExecOutputDelta
            | N::ItemCommandExecutionOutputDelta => "命令输出更新",
            N::ProcessExited => "进程已退出",
            N::ItemCommandExecutionTerminalInteraction => "终端交互",
            N::ServerRequestResolved => "请求已处理",
            N::ItemMcpToolCallProgress => "工具执行更新",
            N::McpServerOauthLoginCompleted
            | N::AccountGatewayOAuthChanged
            | N::ModelProviderAuthRecoveryStarted
            | N::ModelProviderAuthRecoveryCompleted
            | N::AccountLoginCompleted => "认证状态更新",
            N::McpServerStartupStatusUpdated
            | N::McpServerEventStreamNotification
            | N::RemoteControlStatusChanged => "服务状态更新",
            N::AccountUpdated => "账户更新",
            N::AccountRateLimitsUpdated => "额度更新",
            N::ExternalAgentConfigImportProgress | N::ExternalAgentConfigImportCompleted => {
                "配置导入进度"
            }
            N::ItemReasoningSummaryTextDelta
            | N::ItemReasoningSummaryPartAdded
            | N::ItemReasoningTextDelta => "思考过程更新",
            N::ThreadCompacted => "上下文整理",
            N::ModelRerouted | N::ModelVerification => "模型状态更新",
            N::TurnModerationMetadata | N::ModelSafetyBufferingUpdated => "内容审核更新",
            N::Error | N::ThreadRealtimeError => "运行错误",
            N::Warning
            | N::GuardianWarning
            | N::DeprecationNotice
            | N::ConfigWarning
            | N::WindowsWorldWritableWarning => "运行提示",
            N::FuzzyFileSearchSessionUpdated | N::FuzzyFileSearchSessionCompleted => "文件搜索更新",
            N::ThreadRealtimeStarted
            | N::ThreadRealtimeItemAdded
            | N::ThreadRealtimeItemStarted
            | N::ThreadRealtimeItemCompleted
            | N::ThreadRealtimeSdp
            | N::ThreadRealtimeClosed => "实时连接更新",
            N::ThreadRealtimeItemTranscriptDelta
            | N::ThreadRealtimeTranscriptDelta
            | N::ThreadRealtimeTranscriptDone => "转写更新",
            N::ThreadRealtimeOutputAudioDelta => "音频输出更新",
            N::WindowsSandboxSetupCompleted => "运行环境已就绪",
            N::Unknown => "扩展事件",
        },
        WireEventKind::Claude(kind) => match kind {
            C::ActiveGoal => "目标更新",
            C::Assistant if wire.is_service_error() => "运行错误",
            C::User if wire.is_background_task_notification() => "任务更新",
            C::User
                if wire.payload["message"]["content"]
                    .as_array()
                    .is_some_and(|blocks| {
                        !blocks.is_empty()
                            && blocks.iter().all(|b| {
                                b["type"].as_str().is_some_and(|kind| {
                                    kind == "tool_result" || kind.ends_with("_tool_result")
                                })
                            })
                    }) =>
            {
                "工具执行更新"
            }
            C::Assistant | C::User => "消息已更新",
            C::AuthStatus => "认证状态更新",
            C::ControlCancelRequest => "请求已撤回",
            C::ControlRequest if wire.control_kind == Some(ClaudeControlKind::Elicitation) => {
                "请求补充信息"
            }
            C::ControlRequest => "收到交互请求",
            C::ControlResponse => "收到响应",
            C::ConversationReset => "会话已重置",
            C::KeepAlive => "连接保活",
            C::PromptSuggestion => "建议更新",
            C::RateLimitEvent => "额度更新",
            C::Result => "本轮输出结束",
            C::StreamEvent => match &wire.stream_kind {
                Some(ClaudeStreamKind::Error) => "运行错误",
                Some(ClaudeStreamKind::Ping) => "连接保活",
                Some(ClaudeStreamKind::ContentBlockDelta) => match &wire.delta_kind {
                    Some(ClaudeDeltaKind::ThinkingDelta | ClaudeDeltaKind::SignatureDelta) => {
                        "思考过程更新"
                    }
                    Some(ClaudeDeltaKind::InputJsonDelta) => "工具参数更新",
                    Some(ClaudeDeltaKind::CitationsDelta) => "引用更新",
                    _ => "收到消息片段",
                },
                _ => "消息已更新",
            },
            C::SystemApiRetry => "正在重试",
            C::SystemBackgroundTasksChanged
            | C::SystemTaskNotification
            | C::SystemTaskProgress
            | C::SystemTaskStarted
            | C::SystemTaskUpdated => "任务更新",
            C::SystemCommandsChanged | C::SystemPluginInstall => "可用能力更新",
            C::SystemCompactBoundary => "上下文整理",
            C::SystemControlRequestProgress => "请求进度更新",
            C::SystemElicitationComplete => "外部页面操作已完成",
            C::SystemFilesPersisted => "文件已保存",
            C::SystemHookProgress | C::SystemHookResponse | C::SystemHookStarted => "执行进度",
            C::SystemInformational | C::SystemNotification | C::SystemSessionWritesLost => {
                "运行提示"
            }
            C::SystemInit => "会话已连接",
            C::SystemLocalCommandOutput => "命令输出更新",
            C::SystemMemoryRecall => "已读取记忆",
            C::SystemMirrorError => "同步错误",
            C::SystemModelRefusalFallback | C::SystemModelRefusalNoFallback => "模型响应受限",
            C::SystemPermissionDenied => "请求未获批准",
            C::SystemSessionStateChanged | C::SystemStatus | C::SystemWorkerShuttingDown => {
                "运行状态更新"
            }
            C::SystemThinkingTokens => "思考用量更新",
            C::ToolProgress => "工具执行更新",
            C::ToolUseSummary => "工具执行摘要",
            C::Unknown => "扩展事件",
        },
    }
}

/// A short reading view for the activity inspector. Opaque routing values and
/// media bytes belong to the explicitly expanded original record.
pub fn event_summary(event: &AgentEvent) -> Option<String> {
    use fastvibe_core::harness::model::ContentBlock;
    let excerpt = |s: &str| {
        let mut chars = s.trim().chars();
        let mut preview: String = chars.by_ref().take(360).collect();
        if chars.next().is_some() {
            preview.push('…');
        }
        (!preview.is_empty()).then_some(preview)
    };
    match event {
        AgentEvent::SteerResult { outcome, .. } => match outcome {
            fastvibe_core::harness::SteerOutcome::Rejected(reason) => excerpt(reason),
            _ => None,
        },
        AgentEvent::Protocol(w) => w.display_text().and_then(excerpt),
        AgentEvent::Normalized(e) => match &e.change {
            Change::TextDelta { text, .. }
            | Change::ToolSummary { text, .. }
            | Change::Notice { text, .. }
            | Change::NoticeText { text, .. } => excerpt(text),
            Change::TurnEnd(end) => end
                .as_ref()
                .map(|r| super::ending::reason_label(r.reason).into()),
            Change::Message(m) => m.blocks.iter().find_map(|b| match b {
                ContentBlock::Text { text, .. } | ContentBlock::Thinking { text, .. } => {
                    excerpt(text)
                }
                _ => None,
            }),
            Change::Tool(t) => excerpt(&super::tool_summary(t)),
            Change::Task(t) => super::task_display_name(t).and_then(excerpt),
            Change::Interaction(i) => excerpt(&i.title),
            Change::Activity(a) => a
                .detail
                .as_deref()
                .and_then(excerpt)
                .or_else(|| excerpt(super::activity_name(a))),
            Change::Compaction(c) => c.summary.as_deref().and_then(excerpt),
            Change::Git(git) => {
                use fastvibe_core::harness::model::GitEvent;
                match git {
                    GitEvent::Branch { branch } => excerpt(branch),
                    GitEvent::Commit { commits, .. } => {
                        commits.first().and_then(|commit| excerpt(&commit.subject))
                    }
                    GitEvent::Push { upstream, count } => {
                        Some(format!("{upstream} · {count} 个提交"))
                    }
                    GitEvent::PullRequest { url } => excerpt(url),
                }
            }
            Change::Configuration { model, .. } => model.as_deref().and_then(excerpt),
            Change::Settled { error, .. } => error.as_deref().and_then(excerpt),
            Change::State { reason, .. } => reason.as_deref().and_then(excerpt),
            Change::Plan(p) => p
                .explanation
                .as_deref()
                .and_then(excerpt)
                .or_else(|| excerpt(&p.text))
                .or_else(|| p.entries.first().and_then(|e| excerpt(&e.content))),
            Change::Diff { files, diff, .. } => files
                .first()
                .and_then(|f| excerpt(&f.path))
                .or_else(|| excerpt(diff)),
            Change::Usage(u) => u.tokens.total.map(|n| format!("{n} tokens")),
            Change::PromptCache(c) => c
                .ttl_ms
                .map(|ms| format!("有效期 {} 分钟", ms / 60_000))
                .or_else(|| {
                    c.estimated_ttl_ms
                        .map(|ms| format!("预计有效 {} 分钟", ms / 60_000))
                }),
            Change::OutputSpeed(s) => s.recent.last().map(|last| {
                format!(
                    "{}{:.1} tok/s · {} tokens",
                    if last.approximate { "约 " } else { "" },
                    last.rate(),
                    last.tokens
                )
            }),
            Change::RateLimits(r) => r
                .iter()
                .find_map(|l| l.used_percent.map(|n| format!("已使用 {n:.0}%"))),
            Change::FormPageCompleted { server, .. } => Some(server.clone()),
            Change::Session { .. }
            | Change::InteractionReply { .. }
            | Change::InteractionResolved { .. } => None,
        },
        AgentEvent::Content { text, .. }
        | AgentEvent::MessageUpsert { text, .. }
        | AgentEvent::PlanText { text, .. }
        | AgentEvent::Notice { text, .. } => excerpt(text),
        AgentEvent::ToolCallUpsert {
            title, name, error, ..
        } => error
            .as_deref()
            .or(title.as_deref())
            .or(name.as_deref())
            .and_then(excerpt),
        AgentEvent::PlanUpsert { entries, .. } => entries.first().and_then(|e| excerpt(&e.content)),
        AgentEvent::RequestOpened(r) => excerpt(&r.interaction().title),
        AgentEvent::QuestionRequest { question, .. } => excerpt(question),
        AgentEvent::PermissionRequest { title, .. } => excerpt(title),
        AgentEvent::Compaction { summary } => summary.as_deref().and_then(excerpt),
        AgentEvent::Configuration { model, .. } => model.as_deref().and_then(excerpt),
        AgentEvent::Finished { error, .. } | AgentEvent::TurnCompleted { error, .. } => {
            error.as_deref().and_then(excerpt)
        }
        AgentEvent::StateChanged { stop_reason, .. } => stop_reason.as_deref().and_then(excerpt),
        AgentEvent::Usage {
            input_tokens,
            output_tokens,
            ..
        } => {
            let values: Vec<_> = [("输入", input_tokens), ("输出", output_tokens)]
                .into_iter()
                .filter_map(|(label, n)| n.map(|n| format!("{label} {n}")))
                .collect();
            (!values.is_empty()).then(|| values.join(" · "))
        }
        AgentEvent::SessionEdit(edit) => Some(match edit {
            fastvibe_core::harness::SessionEdit::HistoryDelivered => "已接续会话历史".into(),
            fastvibe_core::harness::SessionEdit::Commands(list) => {
                format!("{} 个可用命令", list.len())
            }
            fastvibe_core::harness::SessionEdit::Title(t) => t.clone(),
            fastvibe_core::harness::SessionEdit::PlanApproved(mode) => {
                format!("计划已批准 · {}", mode.label())
            }
            fastvibe_core::harness::SessionEdit::PlanMode(on) => if *on {
                "已启用计划模式"
            } else {
                "已退出计划模式"
            }
            .into(),
        }),
        AgentEvent::SessionReady(_) | AgentEvent::RequestResolved { .. } => None,
    }
}
