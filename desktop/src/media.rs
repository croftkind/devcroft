//! CPU-heavy image conversions shared by artifacts, diagrams, tasks and Wiki.
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::sync::Semaphore;

// Keep the permit inside the blocking job. Cancelling its caller cannot stop a
// rasterization that has already started.
static IMAGE_JOBS: Semaphore = Semaphore::const_new(2);

pub(crate) async fn convert<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = IMAGE_JOBS.acquire().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|e| format!("Image conversion failed: {e}"))?
}

pub(crate) async fn decode_image(data: String) -> Result<Vec<u8>, String> {
    convert(move || STANDARD.decode(data).map_err(|e| e.to_string())).await
}

pub(crate) async fn image_url(mime: String, content: Vec<u8>) -> Result<String, String> {
    convert(move || Ok(format!("data:{mime};base64,{}", STANDARD.encode(content)))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn queued_conversions_cancel_without_starting_and_work_runs_off_thread() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let permits = IMAGE_JOBS.acquire_many(2).await.unwrap();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let queued = convert(move || {
                let _ = tx.send(());
                Ok(())
            });
            // Poll once and drop the waiting future, as an aborted asset batch does.
            assert!(queued.now_or_never().is_none());
            drop(permits);
            assert!(rx.await.is_err());

            let caller = std::thread::current().id();
            let worker = convert(|| Ok(std::thread::current().id())).await.unwrap();
            assert_ne!(caller, worker);
            assert_eq!(
                image_url("image/png".into(), vec![1, 2]).await.unwrap(),
                "data:image/png;base64,AQI="
            );
        });
    }
}
