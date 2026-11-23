use super::{Entry, Item, Picture, PictureSource, Place, ThreadIndex};
use base64::Engine as _;
use fastvibe_app::{
    controller::Controller,
    presentation::{MessagePart, project_display_rows},
};
use fastvibe_core::{
    ReasoningLevel,
    attachment::ImportedAttachment,
    harness::{
        AgentEvent, ClaudeParser, CodexParser, HarnessId, RunState, registry::HarnessRegistry,
    },
    repository::Repository,
};
use serde_json::json;
use std::{fs, path::PathBuf};
use uuid::Uuid;

struct Directory(PathBuf);
impl Directory {
    fn new() -> anyhow::Result<Self> {
        let path = std::env::temp_dir().join(format!("fastvibe-viewer-{}", Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";

fn native_text(
    app: &mut Controller,
    run: Uuid,
    harness: HarnessId,
    text: &str,
) -> anyhow::Result<()> {
    let events = if harness == HarnessId::Codex {
        CodexParser::default().parse(&json!({"method":"item/completed","params":{"threadId":"root","turnId":"turn","item":{"type":"agentMessage","id":"answer","text":text}}}))
    } else {
        ClaudeParser::default().parse(&json!({"type":"assistant","session_id":"root","message":{"id":"answer","content":[{"type":"text","text":text}]}}))
    };
    app.receive_batch(run, &events)
}
fn close_turn(app: &mut Controller, run: Uuid) -> anyhow::Result<()> {
    app.receive(
        run,
        &AgentEvent::Finished {
            state: RunState::Completed,
            error: None,
        },
    )
}

#[test]
fn both_harnesses_share_history_tool_and_draft_navigation_and_keep_the_selected_occurrence_after_reopen()
-> anyhow::Result<()> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(GIF)?;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let directory = Directory::new()?;
        let db = directory.0.join("history.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(directory.0.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let prompt = ImportedAttachment::image("input.gif", "image/gif", bytes.clone())?;
        repo.add_draft_attachments(session, std::slice::from_ref(&prompt))?;
        let first = repo.prepare_draft(session, "review")?.run_id;
        fs::write(directory.0.join("same.gif"), &bytes)?;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        app.receive(first, &AgentEvent::SessionReady("root".into()))?;
        if harness == HarnessId::Codex {
            let mut parser = CodexParser::default();
            for id in ["one", "two"] {
                let events=parser.parse(&json!({"method":"item/completed","params":{"threadId":"root","turnId":"turn","item":{"type":"mcpToolCall","id":id,"server":"media","tool":"read","status":"completed","result":{"content":[{"type":"image","mimeType":"image/gif","data":GIF}]}}}}));
                app.receive_batch(first, &events)?;
            }
        } else {
            let mut parser = ClaudeParser::default();
            for id in ["one", "two"] {
                app.receive_batch(first,&parser.parse(&json!({"type":"assistant","session_id":"root","message":{"id":id,"content":[{"type":"tool_use","id":id,"name":"Read","input":{"file_path":"same.gif"}}]}})))?;
                app.receive_batch(first,&parser.parse(&json!({"type":"user","session_id":"root","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":[{"type":"image","source":{"type":"base64","media_type":"image/gif","data":GIF}}]}]}})))?;
            }
        }
        native_text(
            &mut app,
            first,
            harness,
            "![original](same.gif) [also](./same.gif) ![gone](missing.gif)",
        )?;
        close_turn(&mut app, first)?;
        let other = directory.0.join("next");
        fs::create_dir(&other)?;
        let mut second_bytes = bytes.clone();
        second_bytes[13] = 0x70;
        fs::write(other.join("same.gif"), &second_bytes)?;
        app.set_working_directory(session, &other)?;
        let second = app.repo.prepare(session, "again")?.run_id;
        app.receive(second, &AgentEvent::SessionReady("root".into()))?;
        native_text(&mut app, second, harness, "生成了 `same.gif`")?;
        close_turn(&mut app, second)?;
        let draft = ImportedAttachment::image("draft.gif", "image/gif", bytes.clone())?;
        app.repo
            .add_draft_attachments(session, std::slice::from_ref(&draft))?;
        app.refresh()?;

        let verify = |app: &Controller| -> anyhow::Result<()> {
            let rows = project_display_rows(&app.timeline, app.view.as_ref());
            let mut book = ThreadIndex::default();
            let selected = Item::Attachment(None, draft.attachment.clone());
            let resolved = book
                .changes(app, &rows, session)
                .unwrap()
                .resolve(&app.repo)?;
            let (pages, index) = book.apply(resolved, &selected);
            assert_eq!((pages.len(), index), (6, 5), "{harness:?} {pages:?}");
            assert!(
                matches!(&pages[0],Item::Attachment(Some(place),a) if place.run==first && a.id==prompt.attachment.id)
            );
            for (i, page) in pages[1..3].iter().enumerate() {
                assert!(
                    matches!(page,Item::Reply(place,Picture{source:PictureSource::Inline(_),..}) if place.entry==Entry::Tool(i) && place.run==first)
                );
            }
            assert!(!pages[1].same_page(&pages[2]));
            assert_eq!(
                super::super::adjacent_attachments(&pages, 1).collect::<Vec<_>>(),
                [prompt.attachment.id]
            );
            assert_eq!(
                super::super::adjacent_attachments(&pages, 4).collect::<Vec<_>>(),
                [draft.attachment.id]
            );
            assert_eq!(super::super::adjacent_attachments(&pages, 3).count(), 0);
            for (i, run, expected) in [(3, first, &bytes), (4, second, &second_bytes)] {
                let Item::Reply(place, picture) = &pages[i] else {
                    panic!("expected file")
                };
                assert_eq!(picture.name, "same.gif");
                assert_eq!(place.run, run);
                assert_eq!(
                    &picture
                        .source
                        .bytes(app.repo.run_directory(run)?.as_deref())?,
                    expected
                );
            }
            assert!(book.changes(app, &rows, session).is_none());
            assert!(book.changes(app, &rows, Uuid::new_v4()).is_none());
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

#[test]
fn inserting_an_image_before_an_open_file_keeps_its_zoom_target_and_draft_only_edits_reuse_all_turns()
-> anyhow::Result<()> {
    let directory = Directory::new()?;
    let repo = Repository::open(directory.0.join("live.db"))?;
    let project = repo.add_project(directory.0.clone())?;
    let session = repo.create_session(project)?;
    let run = repo.prepare(session, "generate")?.run_id;
    let mut app = Controller::new(repo, HarnessRegistry::default())?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(GIF)?;
    for file in ["first.gif", "current.gif"] {
        fs::write(directory.0.join(file), &bytes)?;
    }
    app.receive(run, &AgentEvent::SessionReady("root".into()))?;
    let mut parser = CodexParser::default();
    let partial=parser.parse(&json!({"method":"item/agentMessage/delta","params":{"threadId":"root","turnId":"turn","itemId":"answer","delta":"![view](current.gif)"}}));
    app.receive_batch(run, &partial)?;
    let rows = project_display_rows(&app.timeline, app.view.as_ref());
    let mut book = ThreadIndex::default();
    let place = Place::new(
        run,
        Entry::Message(MessagePart {
            message: 1,
            block: 0,
        }),
    )
    .child(0);
    let picture = Picture {
        name: "current.gif".into(),
        source: PictureSource::File("current.gif".into()),
    };
    let selected = Item::Reply(place.markdown(0, &picture), picture);
    let (pages, index) = book.apply(
        book.changes(&app, &rows, session)
            .unwrap()
            .resolve(&app.repo)?,
        &selected,
    );
    assert_eq!((pages.len(), index), (1, 0));
    native_text(
        &mut app,
        run,
        HarnessId::Codex,
        "![new](first.gif) ![view](./current.gif)",
    )?;
    let rows = project_display_rows(&app.timeline, app.view.as_ref());
    let (pages, index) = book.apply(
        book.changes(&app, &rows, session)
            .unwrap()
            .resolve(&app.repo)?,
        &selected,
    );
    assert_eq!((pages.len(), index), (2, 1));
    let draft = ImportedAttachment::image("draft.gif", "image/gif", bytes)?;
    app.repo
        .add_draft_attachments(session, std::slice::from_ref(&draft))?;
    app.refresh()?;
    let change = book.changes(&app, &rows, session).unwrap();
    assert!(change.changed.is_empty());
    let (pages, index) = book.apply(change.resolve(&app.repo)?, &selected);
    assert_eq!((pages.len(), index), (3, 1));
    let detached = pages[2].clone();
    app.repo
        .remove_draft_attachment(session, draft.attachment.id)?;
    app.refresh()?;
    let (pages, index) = book.apply(
        book.changes(&app, &rows, session)
            .unwrap()
            .resolve(&app.repo)?,
        &detached,
    );
    assert_eq!((pages.len(), index), (3, 2));
    assert!(pages[index].same_page(&detached));
    Ok(())
}

#[test]
fn split_pane_gallery_uses_the_session_and_draft_of_the_pane_that_opened_it() -> anyhow::Result<()>
{
    let directory = Directory::new()?;
    let repo = Repository::open(directory.0.join("panes.db"))?;
    let project = repo.add_project(directory.0.clone())?;
    let host_session = repo.create_session(project)?;
    let mut host = Controller::new(repo, HarnessRegistry::default())?;
    let mut peer = host.for_pane(Uuid::new_v4())?;
    let peer_session = peer.new_session()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(GIF)?;
    for (pane, session, file) in [
        (&mut host, host_session, "host.gif"),
        (&mut peer, peer_session, "peer.gif"),
    ] {
        fs::write(directory.0.join(file), &bytes)?;
        let run = pane.repo.prepare(session, "look")?.run_id;
        pane.receive(run, &AgentEvent::SessionReady("root".into()))?;
        native_text(pane, run, HarnessId::Codex, &format!("![图]({file})"))?;
        close_turn(pane, run)?;
        let draft = ImportedAttachment::image(file, "image/gif", bytes.clone())?;
        pane.repo.add_draft_attachments(session, &[draft])?;
        pane.refresh()?;
    }
    let mut book = ThreadIndex::default();
    let rows = project_display_rows(&peer.timeline, peer.view.as_ref());
    let selected = Item::Attachment(None, peer.active().unwrap().draft_attachments[0].clone());
    let update = book
        .changes(&peer, &rows, peer_session)
        .unwrap()
        .resolve(&peer.repo)?;
    let (pages, index) = book.apply(update, &selected);
    assert_eq!(index, 1);
    assert_eq!(
        pages.iter().map(Item::name).collect::<Vec<_>>(),
        ["peer.gif", "peer.gif"]
    );
    let host_rows = project_display_rows(&host.timeline, host.view.as_ref());
    assert!(book.changes(&host, &host_rows, peer_session).is_none());
    peer.select_session(host_session)?;
    let rows = project_display_rows(&peer.timeline, peer.view.as_ref());
    assert!(book.changes(&peer, &rows, peer_session).is_none());
    Ok(())
}

#[test]
fn pictures_and_videos_keep_thread_order_and_selection_after_reopen() -> anyhow::Result<()> {
    use super::Clip;
    use fastvibe_app::presentation::pictures::PlaybackKind;
    for harness in [HarnessId::Codex, HarnessId::ClaudeCode] {
        let directory = Directory::new()?;
        for name in ["a.gif", "b.gif", "clip.mp4", "note.wav"] {
            fs::write(directory.0.join(name), b"fixture")?;
        }
        let db = directory.0.join("history.db");
        let repo = Repository::open(&db)?;
        let project = repo.add_project(directory.0.clone())?;
        let session = repo.create_session(project)?;
        repo.selection(session, harness, "default".into(), ReasoningLevel::Default)?;
        let run = repo.prepare(session, "show")?.run_id;
        let mut app = Controller::new(repo, HarnessRegistry::default())?;
        app.receive(run, &AgentEvent::SessionReady("root".into()))?;
        let content = json!([
            {"type":"image","data":GIF,"mimeType":"image/gif"},
            {"type":"resource","resource":{"uri":"file:///render.mp4","mimeType":"video/mp4","blob":"YQ=="}},
            {"type":"audio","mimeType":"audio/wav","data":"Yg=="}
        ]);
        if harness == HarnessId::Codex {
            let events = CodexParser::default().parse(&json!({"method":"item/completed","params":{"threadId":"root","turnId":"turn","item":{"type":"mcpToolCall","id":"tool","tool":"render","status":"completed","result":{"content":content}}}}));
            app.receive_batch(run, &events)?;
        } else {
            let mut parser = ClaudeParser::default();
            for frame in [
                json!({"type":"assistant","session_id":"root","message":{"id":"call","content":[{"type":"tool_use","id":"tool","name":"mcp__tools__render","input":{}}]}}),
                json!({"type":"user","session_id":"root","message":{"content":[{"type":"tool_result","tool_use_id":"tool","content":content}]}}),
            ] {
                app.receive_batch(run, &parser.parse(&frame))?;
            }
        }
        native_text(
            &mut app,
            run,
            harness,
            "![a](a.gif)\n\n[视频](./clip.mp4) 和 `note.wav`\n\n![b](b.gif)\n\n`clip.mp4` 与 [缺失](lost.mp4)",
        )?;
        close_turn(&mut app, run)?;
        let verify = |app: &Controller| -> anyhow::Result<()> {
            let rows = project_display_rows(&app.timeline, app.view.as_ref());
            let body = app.view.as_ref().unwrap().runs.last().unwrap();
            let i = body.view.messages.iter().position(|m| {
                m.value.blocks.iter().any(|block| {
                    matches!(block, fastvibe_core::harness::model::ContentBlock::Text { text, .. } if text.starts_with("![a]"))
                })
            }).expect("projected reply");
            let place = Place::new(
                run,
                Entry::Message(MessagePart {
                    message: i,
                    block: 0,
                }),
            )
            .child(0);
            let selected = Item::Video(place, Clip::file("clip.mp4".into(), PlaybackKind::Video));
            let mut book = ThreadIndex::default();
            let update = book
                .changes(app, &rows, session)
                .unwrap()
                .resolve(&app.repo)?;
            let (pages, index) = book.apply(update, &selected);
            assert_eq!((index, pages.len()), (3, 5), "{harness:?} {pages:?}");
            assert!(
                matches!(&pages[0], Item::Reply(place, _) if matches!(place.entry,Entry::Tool(_)))
            );
            assert!(
                matches!(&pages[1], Item::Video(place, clip) if matches!(place.entry,Entry::Tool(_)) && matches!(clip.source, PictureSource::Inline(_)))
            );
            assert_eq!(
                [pages[2].name(), pages[3].name(), pages[4].name()],
                ["a.gif", "clip.mp4", "b.gif"]
            );
            assert!(pages[3].same_page(&selected));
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
