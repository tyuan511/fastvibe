use super::{
    Attachment, AttachmentKind, ChipLayout, MarkdownNode, Node, Path, ProjectPaths, Resolver,
    SlashCommand, Target, Uuid,
};
use gpui_kit::base::text::{
    MarkdownExtensions,
    editor_host::{BlockNode, parse_markdown},
};
use gpui_kit::base::text::{MarkdownParseContext, MarkdownPlugin};
use std::sync::Arc;

fn command() -> SlashCommand {
    SlashCommand {
        name: "review".into(),
        hint: String::new(),
        description: String::new(),
    }
}
fn file(name: &str, relative: &str, kind: AttachmentKind) -> Attachment {
    Attachment {
        id: Uuid::new_v4(),
        name: name.into(),
        kind,
        path: Some(Path::new("/work").join(relative)),
        source_path: None,
        mime_type: None,
        size: None,
    }
}

#[test]
fn prompt_mentions_bind_to_sent_attachments_before_the_project_and_preserve_line_ranges() {
    let mut symlink = file("other.md", "elsewhere/other.md", AttachmentKind::File);
    symlink.source_path = Some("/work/linked/test.md".into());
    let mut via_alias = file("test.md", "a/test.md", AttachmentKind::File);
    via_alias.source_path = Some("/alias-for-work/a/test.md".into());
    let attachments = [
        file("test.md", "b/test.md", AttachmentKind::File),
        via_alias,
        symlink,
        file("shot.png", "shot.png", AttachmentKind::Image),
        file("pasted.txt", "pasted.txt", AttachmentKind::Text),
    ];
    let paths = ProjectPaths {
        files: vec!["a/test.md".into(), "有 空格.txt".into()],
        folders: vec!["a/".into()],
    };
    let r = Resolver {
        root: Some(Path::new("/work")),
        paths: Some(&paths),
        attachments: &attachments,
        commands: &[command()],
    };
    let source = "/review 看＠a/test.md#L2-L4，@test.md:7、**@linked/test.md** 和 @\"有 空格.txt\":3–6。 @a/ @shot.png @pasted.txt @unknown";
    let (_, layout) = ChipLayout::prepare(source, &r).unwrap();
    let shown: Vec<_> = layout.nodes.values().collect();
    assert_eq!(
        shown.iter().map(|c| c.raw.as_str()).collect::<Vec<_>>(),
        [
            "/review",
            "＠a/test.md#L2-L4",
            "@test.md:7",
            "@linked/test.md",
            "@\"有 空格.txt\":3–6",
            "@a/",
            "@shot.png"
        ]
    );
    assert_eq!(shown[1].target, Target::Attachment(attachments[1].clone()));
    assert_eq!(shown[2].target, Target::Attachment(attachments[0].clone()));
    assert_eq!(shown[3].target, Target::Attachment(attachments[2].clone()));
    assert_eq!(shown[1].lines, Some((2, 4)));
    assert_eq!(shown[4].lines, Some((3, 6)));
    assert!(
        matches!(&shown[4].target,Target::Project {path,folder:false,..} if path=="有 空格.txt")
    );
    assert!(matches!(&shown[5].target,Target::Project {path,folder:true,..} if path=="a"));
    assert_eq!(
        layout.named,
        attachments[..4].iter().map(|a| a.id).collect()
    );
}

#[test]
fn link_labels_and_targets_respect_markdown_and_sentence_boundaries() {
    let r = Resolver {
        root: None,
        paths: None,
        attachments: &[],
        commands: &[command()],
    };
    let source = "看http://localhost:3080/a。再看 https://example.org/one_(two)). 和 <https://example.org/help>。 [自定义](https://example.org/) `https://example.org/code`\n\n```\n/review https://example.org/fence\n```\n\n/review [x](fastvibe-sent:chip)";
    let (_, layout) = ChipLayout::prepare(source, &r).unwrap();
    let shown: Vec<_> = layout.nodes.values().collect();
    assert_eq!(
        shown.iter().map(|c| c.raw.as_str()).collect::<Vec<_>>(),
        [
            "http://localhost:3080/a",
            "https://example.org/one_(two)",
            "https://example.org/help"
        ]
    );
    assert!(
        matches!(&shown[0].target,Target::Url {host,tail,local:true,..} if host=="localhost:3080" && tail=="/a")
    );
    for literal in [
        "/unknown",
        " /review",
        "\\`/review\\`",
        "[label](https://example.org)",
        "user@example.org",
        "`@example`",
        "`https://example.org`",
        "https://name@example.org",
    ] {
        assert!(ChipLayout::prepare(literal, &r).is_none(), "{literal}");
    }
}

#[test]
fn native_parser_keeps_copy_and_find_text_for_each_action_and_ignores_authored_markers() {
    struct Parser(Arc<ChipLayout>);
    impl MarkdownPlugin for Parser {
        fn name(&self) -> &str {
            "sent-prompt-chip"
        }
        fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
            self.0.parse(node, cx.offset())
        }
    }
    let attachments = [file("readme.md", "readme.md", AttachmentKind::File)];
    let r = Resolver {
        attachments: &attachments,
        commands: &[command()],
        root: Some(Path::new("/work")),
        paths: None,
    };
    let source = "/review 看＠readme.md，**@readme.md:4** 和 https://example.org/。\n\n保留 <fastvibe-sent:chip> 和 `@readme.md`。";
    let (display, layout) = ChipLayout::prepare(source, &r).unwrap();
    let blocks = parse_markdown(
        &display,
        Arc::new(MarkdownExtensions::default().plugin(Parser(Arc::new(layout)))),
    )
    .unwrap();
    let mut paragraphs = vec![];
    let mut actions = vec![];
    for node in &blocks {
        let BlockNode::Paragraph(p) = node else {
            panic!("unexpected node {node:?}")
        };
        paragraphs.push(p.children().iter().map(|i| i.text()).collect::<String>());
        actions.extend(
            p.children()
                .iter()
                .filter_map(|i| i.as_custom())
                .map(|c| c.as_text()),
        );
    }
    assert_eq!(
        paragraphs,
        [
            "/review 看＠readme.md，@readme.md:4 和 https://example.org/。",
            "保留 fastvibe-sent:chip 和 @readme.md。"
        ]
    );
    assert_eq!(
        actions,
        [
            "/review",
            "＠readme.md",
            "@readme.md:4",
            "https://example.org/"
        ]
    );
}

#[test]
fn recorded_prompts_open_files_from_their_own_turn_before_and_after_reopening() -> anyhow::Result<()>
{
    use fastvibe_app::controller::Controller;
    use fastvibe_app::presentation::{DisplayRow, display_message_blocks, project_display_rows};
    use fastvibe_core::{
        ReasoningLevel,
        attachment::ImportedAttachment,
        harness::{
            AgentEvent, HarnessId, RunState, model::ContentBlock, registry::HarnessRegistry,
        },
        repository::Repository,
        worktree::{browser, mentions::project_paths},
    };
    use std::fs;
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let temp = Directory(std::env::temp_dir().join(format!("fastvibe-prompt-{}", Uuid::new_v4())));
    fs::create_dir(&temp.0)?;
    for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
        let db = temp.0.join(Uuid::new_v4().to_string());
        let dirs = [
            temp.0.join(Uuid::new_v4().to_string()),
            temp.0.join(Uuid::new_v4().to_string()),
        ];
        for (i, root) in dirs.iter().enumerate() {
            fs::create_dir(root)?;
            fs::write(root.join("report.txt"), format!("turn {i}\n文件内容\n"))?;
        }
        let repo = Repository::open(&db)?;
        let project = repo.add_project(dirs[0].clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        let mut runs = vec![];
        for (i, root) in dirs.iter().enumerate() {
            app.set_working_directory(session, root)?;
            let attachment = if i == 0 {
                let file = ImportedAttachment::from_path(&root.join("report.txt"))?;
                app.repo
                    .add_draft_attachments(session, std::slice::from_ref(&file))?;
                Some(file.attachment.id)
            } else {
                None
            };
            let run = app
                .repo
                .prepare_draft(session, "/review @report.txt:2")?
                .run_id;
            app.receive(
                run,
                &AgentEvent::Finished {
                    state: RunState::Completed,
                    error: None,
                },
            )?;
            runs.push((run, attachment));
        }
        let verify = |app: &Controller| -> anyhow::Result<()> {
            let view = app.view.as_ref().unwrap();
            let rows = project_display_rows(&app.timeline, Some(view));
            for (i, (run, attached)) in runs.iter().enumerate() {
                let parts = rows
                    .iter()
                    .find_map(|row| match row {
                        DisplayRow::Message { run_id, parts } if run_id == run => Some(parts),
                        _ => None,
                    })
                    .unwrap();
                let mut blocks = display_message_blocks(&view.runs[i].view, parts);
                let attachments = crate::ui::transcript::take_sent_attachments(
                    &mut blocks,
                    &app.repo.sent_attachments(*run)?,
                );
                let origin = app.repo.run_directory(*run)?.unwrap();
                let paths = project_paths(&origin)?;
                let resolver = Resolver {
                    attachments: &attachments,
                    commands: &[command()],
                    root: Some(&origin),
                    paths: Some(&paths),
                };
                let ContentBlock::Text { text, .. } = &blocks[0] else {
                    panic!("missing prompt")
                };
                let (_, layout) = ChipLayout::prepare(text, &resolver).unwrap();
                let chips: Vec<_> = layout.nodes.values().collect();
                assert_eq!(chips.len(), 2);
                assert_eq!(chips[1].lines, Some((2, 2)));
                let relative = match &chips[1].target {
                    Target::Attachment(a) => {
                        assert_eq!(Some(a.id), *attached);
                        a.relative_path(&origin)
                            .expect("an attachment in the run directory")
                    }
                    Target::Project { root, path, .. } => {
                        assert!(attached.is_none());
                        assert_eq!(&origin, root);
                        Path::new(path)
                    }
                    other => panic!("unexpected chip {other:?}"),
                };
                let browser::Preview::Text { value, .. } = browser::file(&origin, relative)? else {
                    panic!("expected a file preview")
                };
                assert_eq!(value, format!("turn {i}\n文件内容\n"));
            }
            Ok(())
        };
        verify(&app)?;
        drop(app);
        verify(&Controller::new(
            Repository::open(&db)?,
            HarnessRegistry::default(),
        )?)?;
    }
    Ok(())
}
