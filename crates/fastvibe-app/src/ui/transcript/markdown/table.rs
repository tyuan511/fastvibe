use super::*;
use gpui_kit::base::TableData;

fn table_csv(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut output = String::new();
    let columns = rows.iter().map(Vec::len).fold(headers.len(), usize::max);
    for (row_index, row) in std::iter::once(headers)
        .chain(rows.iter().map(Vec::as_slice))
        .enumerate()
    {
        if row_index > 0 {
            output.push_str("\r\n");
        }
        for column in 0..columns {
            if column > 0 {
                output.push(',');
            }
            let Some(cell) = row.get(column) else {
                continue;
            };
            if cell.contains([',', '"', '\n', '\r']) {
                output.push('"');
                output.push_str(&cell.replace('"', "\"\""));
                output.push('"');
            } else {
                output.push_str(cell);
            }
        }
    }
    output
}

struct Export {
    markdown: SharedString,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl From<&TableData> for Export {
    fn from(table: &TableData) -> Self {
        Self {
            markdown: table.markdown.clone().into(),
            headers: table.headers.clone(),
            rows: table.rows.clone(),
        }
    }
}

pub(in super::super) fn table_footer(
    table: &TableData,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Div {
    let key = format!(
        "md-table-{}",
        table.span.as_ref().map_or(0, |range| range.start)
    );
    let rows = table.rows.len();
    let columns = table
        .rows
        .iter()
        .map(Vec::len)
        .fold(table.headers.len(), usize::max);
    // The native table keeps the same snapshot while its contents are unchanged.
    // Button handlers retain the snapshot they displayed, even if streaming continues
    // while the platform save dialog is open.
    let snapshot =
        window.use_keyed_state(SharedString::from(format!("{key}-export")), cx, |_, _| {
            Arc::new(Export::from(table))
        });
    if snapshot.read(cx).markdown.as_ref() != table.markdown {
        snapshot.update(cx, |state, _| *state = Arc::new(Export::from(table)));
    }
    let snapshot = snapshot.read(cx).clone();
    div()
        .w_full()
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(12.))
        .pl(px(12.))
        .pr(px(8.))
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(div().flex_1().child(format!("{rows} 行 · {columns} 列")))
        .child(copy_action(
            &key,
            "复制 Markdown",
            snapshot.markdown.clone(),
            24.,
            window,
            cx,
        ))
        .child(
            action(format!("{key}-csv").into(), "下载 CSV", 24.)
                .child(app_icon("icons/hugeicons/download.svg").size(crate::ui::tokens::ICON_SM))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let directory = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
                    let path = cx.prompt_for_new_path(&directory, Some("table.csv"));
                    let snapshot = snapshot.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let result: anyhow::Result<()> = async {
                                if let Some(path) = path.await?? {
                                    cx.background_executor()
                                        .spawn(async move {
                                            std::fs::write(
                                                path,
                                                table_csv(&snapshot.headers, &snapshot.rows),
                                            )
                                        })
                                        .await?;
                                }
                                Ok(())
                            }
                            .await;
                            if let Err(error) = result {
                                let _ = cx.update(|window, cx| {
                                    window.push_notification(
                                        Notification::error(format!("导出 CSV 失败：{error}")),
                                        cx,
                                    )
                                });
                            }
                        })
                        .detach();
                }),
        )
}

#[cfg(test)]
mod tests {
    #[test]
    fn csv_escapes_values_preserves_unicode_and_pads_streamed_rows() {
        let header = ["名称".into(), "内容".into()];
        let rows = vec![vec!["中文,é".into(), "x\"y\r\nz".into()], vec!["".into()]];
        assert_eq!(
            super::table_csv(&header, &rows),
            "名称,内容\r\n\"中文,é\",\"x\"\"y\r\nz\"\r\n,"
        );
    }
}
