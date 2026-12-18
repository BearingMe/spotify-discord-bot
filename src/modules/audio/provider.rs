use std::{future::Future, pin::Pin, sync::Arc};

use anyhow::Result;
use tokio::sync::{mpsc::UnboundedSender, watch};

use super::AudioBridge;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderEvent {
    Activity(String),
    PlaybackDiscontinuity,
}

/// Generic contract for a provider that supplies live audio to the application.
pub trait AudioProvider: Send + Sync {
    /// Return a short name identifying the provider.
    fn name(&self) -> &'static str;

    /// Report whether the provider currently has a live connection.
    fn is_connected(&self) -> bool;

    /// Start the provider, feeding audio into the bridge and events into the channel.
    fn start<'a>(
        &'a self,
        audio_bridge: Arc<AudioBridge>,
        events: UnboundedSender<ProviderEvent>,
        shutdown: &'a mut watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestProvider;

    impl AudioProvider for TestProvider {
        fn name(&self) -> &'static str {
            "test"
        }

        fn is_connected(&self) -> bool {
            true
        }

        fn start<'a>(
            &'a self,
            _audio_bridge: Arc<AudioBridge>,
            events: UnboundedSender<ProviderEvent>,
            _shutdown: &'a mut watch::Receiver<bool>,
        ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async move {
                let _ = events.send(ProviderEvent::Activity("ready".to_owned()));
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn provider_contract_supports_trait_objects_and_generic_events() {
        let provider: Arc<dyn AudioProvider> = Arc::new(TestProvider);
        assert_eq!(provider.name(), "test");
        assert!(provider.is_connected());

        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let (_shutdown_sender, mut shutdown) = watch::channel(false);
        provider
            .start(Arc::new(AudioBridge::new()), events, &mut shutdown)
            .await
            .unwrap();
        assert_eq!(
            received.recv().await,
            Some(ProviderEvent::Activity("ready".to_owned()))
        );
    }
}
