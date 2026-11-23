use super::{Chip, Target, link_at, preview_lines};
use crate::ui::composer::suggestions::draft_content;
use fastvibe_core::{
    HarnessId, ReasoningLevel,
    attachment::ImportedAttachment,
    harness::commands::SlashCommand,
    repository::{MessageRepository, Repository},
};
use gpui_kit::component::input::InputContent;
use std::{fs, path::PathBuf};
use uuid::Uuid;

#[test]
fn only_a_single_complete_web_link_offers_keep_as_text() {
    for text in [
        "www.example.org",
        "https://a.example/x。",
        "https://a.example/x).",
        "见 https://a.example",
        "https://a.example https://b.example",
        "https://me:pw@example.org",
        "file:///tmp/a",
    ] {
        assert!(Chip::pasted_url(text).is_none(), "{text}");
    }
    let raw = "http://localhost:8080/a_(b)?q=1";
    let chip = Chip::pasted_url(raw).unwrap();
    assert!(
        matches!(&chip.target, Target::Url { local:true, host, tail, .. } if host == "localhost:8080" && tail == "/a_(b)?q=1")
    );
    let token = chip.editor_token(None);
    let prefix = format!("前文 {raw} 后文 ");
    let text = format!("{prefix}{raw}。");
    let second = prefix.len()..prefix.len() + raw.len();
    let doc = draft_content(text, None, &[], &[]);
    assert_eq!(doc.tokens().len(), 2);
    assert_eq!(
        link_at(&second, &token, doc.text(), doc.tokens()),
        Some(raw)
    );
    let plain = InputContent::new(doc.text().clone())
        .with_token(doc.tokens()[0].range(), token.clone())
        .unwrap();
    assert!(link_at(&second, &token, plain.text(), plain.tokens()).is_none());
    assert!(link_at(&second, &token, "已替换", doc.tokens()).is_none());
}

#[test]
fn previews_include_the_addressed_lines_and_fit_the_available_height() {
    let book = (1..=30)
        .map(|i| format!("第 {i} 行"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let first = preview_lines(&book, None, 40);
    assert_eq!(first.lines.len(), 6);
    assert!(!first.more);
    let full = preview_lines(&book, Some((3, 24)), 22);
    assert_eq!(full.lines.first().unwrap(), &(2, "第 2 行".into()));
    assert_eq!(full.lines.last().unwrap(), &(23, "第 23 行".into()));
    assert!(full.more);
    let last = preview_lines(&book, Some((29, usize::MAX)), 10);
    assert_eq!(
        last.lines.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [28, 29, 30]
    );
    assert!(!last.more);
    assert!(preview_lines(&book, Some((100, 101)), 6).lines.is_empty());
}

#[test]
fn both_harnesses_reopen_draft_targets_and_send_the_original_text() -> anyhow::Result<()> {
    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let temp = Directory(std::env::temp_dir().join(format!("fastvibe-draft-{}", Uuid::new_v4())));
    fs::create_dir(&temp.0)?;
    let root = temp.0.join("项目");
    fs::create_dir_all(root.join("目录"))?;
    fs::write(root.join("目录/带 空格.txt"), "甲\n乙\n丙\n丁")?;
    fs::write(root.join("带 空格.txt"), "另一个文件")?;
    fs::write(root.join("chapter:3"), "literal")?;
    fs::write(temp.0.join("外部.txt"), "outside")?;
    let selected = ImportedAttachment::from_path(&root.join("目录/带 空格.txt"))?;
    let embedded = ImportedAttachment::image(
        "截图.png",
        "image/png",
        include_bytes!("../../../../assets/brand/app-icon-light.png").to_vec(),
    )?;
    let attachments = [
        ImportedAttachment::from_path(&root.join("带 空格.txt"))?,
        selected.clone(),
        ImportedAttachment::from_path(&root.join("chapter:3"))?,
        ImportedAttachment::from_path(&temp.0.join("外部.txt"))?,
        embedded.clone(),
    ];
    let raw = "/review 前文 ＠\"目录/带 空格.txt\":2–4 @chapter:3 @外部.txt @截图.png https://localhost:8080/a_(b)?q=1";
    let commands = [SlashCommand {
        name: "review".into(),
        description: String::new(),
        hint: String::new(),
    }];
    for harness in [HarnessId::ClaudeCode, HarnessId::Codex] {
        let db = temp.0.join(Uuid::new_v4().to_string());
        let repo = Repository::open(&db)?;
        let project = repo.add_project(root.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        repo.add_draft_attachments(session, &attachments)?;
        repo.draft(session, raw.into())?;
        drop(repo);

        let repo = Repository::open(&db)?;
        let chat = repo.session(session)?;
        let root = Some(chat.working_directory.as_path());
        let doc = draft_content(chat.draft, root, &chat.draft_attachments, &commands);
        assert_eq!(doc.text().as_ref(), raw);
        let chips: Vec<_> = doc
            .tokens()
            .iter()
            .map(|s| {
                assert_eq!(&raw[s.range()], s.token().text().as_ref());
                Chip::from_editor(s.token(), root, &chat.draft_attachments).unwrap()
            })
            .collect();
        assert_eq!(chips.len(), 6);
        assert!(matches!(chips[0].target, Target::Command(ref name) if name == "review"));
        for (i, attachment) in attachments.iter().enumerate().skip(1) {
            assert_eq!(
                chips[i].target,
                Target::Attachment(attachment.attachment.clone())
            );
            assert!(Chip::references(
                doc.tokens()[i].token(),
                root,
                &attachment.attachment
            ));
        }
        assert!(!Chip::references(
            doc.tokens()[1].token(),
            root,
            &attachments[0].attachment
        ));
        assert_eq!(chips[1].lines, Some((2, 4)));
        assert_eq!(chips[2].lines, None);
        assert_eq!(
            doc.tokens()[4].token().id().as_ref(),
            embedded.attachment.resource_id()
        );
        assert!(
            matches!(&chips[5].target, Target::Url { local:true, host, .. } if host == "localhost:8080")
        );
        let run = repo.prepare_draft(session, doc.text())?;
        assert_eq!(run.request.prompt, raw);
        assert_eq!(run.request.attachments.len(), attachments.len());
        assert_eq!(repo.messages(session)?[0].content, raw);
    }
    Ok(())
}
