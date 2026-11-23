//! Short-lived queries to the installed driver. No thread or turn is created.
use super::*;
use std::time::Duration;

pub(super) fn read<T: Send + 'static>(
    driver: HarnessId,
    exe: String,
    cwd: Option<PathBuf>,
    timeout: Duration,
    timeout_message: &'static str,
    query: impl AsyncFnOnce(&mut Rpc) -> Result<T> + Send + 'static,
) -> async_channel::Receiver<Result<T, String>> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let result = (|| -> Result<_> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(async {
                if tx.is_closed() {
                    anyhow::bail!("查询已关闭");
                }
                let mut cmd = Command::new(exe);
                if driver == HarnessId::Codex {
                    cmd.arg("app-server");
                } else {
                    cmd.args([
                        "-p",
                        "--input-format",
                        "stream-json",
                        "--output-format",
                        "stream-json",
                        "--verbose",
                        "--no-session-persistence",
                    ]);
                }
                if let Some(cwd) = cwd {
                    cmd.current_dir(cwd);
                }
                #[cfg(unix)]
                cmd.process_group(0);
                let mut child = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()?;
                let mut rpc = Rpc {
                    stdin: child.stdin.take(),
                    lines: BufReader::new(child.stdout.take().context("缺少标准输出")?).lines(),
                    next: 0,
                    pending: Default::default(),
                };
                let result = tokio::select! {
                    _ = tx.closed() => Err(anyhow::anyhow!("查询已关闭")),
                    result = tokio::time::timeout(timeout, query(&mut rpc)) =>
                        result.context(timeout_message).and_then(|r| r),
                };
                kill(&mut child).await;
                result
            })
        })();
        let _ = tx.try_send(result.map_err(|e| format!("{e:#}")));
    });
    rx
}
