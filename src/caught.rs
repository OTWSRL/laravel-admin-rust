//! Another package's code, with a panic in it as an error.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::task::Poll;

/// What `asked` comes to. A panic in it is an error like any other failure of the package's: the
/// page it was asked for stands without it.
///
/// What `asked` changed in memory before it panicked stays as it was left. It is a package's own
/// state, and what the framework does with a handler that panics is no different.
pub(crate) async fn caught<T>(asked: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    let mut asked = pin!(asked);

    std::future::poll_fn(|context| {
        catch_unwind(AssertUnwindSafe(|| asked.as_mut().poll(context)))
            .unwrap_or_else(|_| Poll::Ready(Err(laravel::Error::msg("it panicked"))))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::caught;

    #[laravel::test]
    async fn a_panic_is_an_error_and_an_answer_is_itself() {
        assert_eq!(caught(async { Ok(7) }).await.unwrap(), 7);
        let late = caught::<()>(async {
            laravel::task::spawn(async {}).await.ok();
            panic!("a package fell over")
        });
        assert_eq!(late.await.unwrap_err().to_string(), "it panicked");
        let error = caught::<()>(async { Err(laravel::Error::msg("no")) })
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "no");
    }
}
