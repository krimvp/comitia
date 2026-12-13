//! Wakeups are hints. Subscribers must authenticate again and read a fresh
//! database snapshot. Neither a hint nor the lack of one proves a change.
use super::Store;
use sqlx::{PgPool, postgres::PgListener};
use std::sync::{Arc, OnceLock};
use tokio::{
    sync::watch,
    task::JoinHandle,
    time::{Duration, sleep, timeout},
};

// A fixed number of channels bounds memory regardless of the number of
// conversations. A collision costs one extra read. No identifier or message
// crosses PostgreSQL's database-wide notification channel.
type Signals = [watch::Sender<()>; 256];

pub struct Changes {
    signals: Arc<Signals>,
    listener: OnceLock<JoinHandle<()>>,
}

impl Default for Changes {
    fn default() -> Self {
        Self {
            signals: Arc::new(std::array::from_fn(|_| watch::channel(()).0)),
            listener: OnceLock::new(),
        }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        if let Some(task) = self.listener.get() {
            task.abort();
        }
    }
}

fn wake(signals: &Signals, bucket: Option<u8>) {
    if let Some(bucket) = bucket {
        signals[usize::from(bucket)].send_replace(());
    } else {
        // Revocation can affect descendants in other conversations.
        for channel in signals {
            if channel.receiver_count() > 0 {
                channel.send_replace(());
            }
        }
    }
}

impl Changes {
    pub fn subscribe(&self, bucket: u8) -> watch::Receiver<()> {
        self.signals[usize::from(bucket)].subscribe()
    }

    /// Start one listener per service on the first authorized wait. Keep a
    /// connection available to serve requests even with a custom small pool.
    pub fn listen(&self, store: &Store) {
        if let Store::Remote(pool) = store
            && pool.options().get_max_connections() > 1
        {
            self.listener
                .get_or_init(|| tokio::spawn(listen(pool.clone(), self.signals.clone())));
        }
    }

    /// Run only after commit. A full notification queue, a revoked pg_notify
    /// privilege or a broken connection must never roll back an accepted write.
    /// A missing bucket wakes every waiter after an access change.
    pub async fn publish(&self, store: &Store, bucket: Option<u8>) {
        wake(&self.signals, bucket);
        if let Store::Remote(pool) = store {
            let payload = bucket.map_or_else(|| "*".to_string(), |b| b.to_string());
            let notify = sqlx::query("SELECT pg_catalog.pg_notify('comitia_changes_v1', $1)")
                .bind(payload)
                .execute(pool);
            let _ = timeout(Duration::from_millis(250), notify).await;
        }
    }
}

async fn listen(pool: PgPool, signals: Arc<Signals>) {
    while !pool.is_closed() {
        let _ = listen_until_error(&pool, &signals).await;
        sleep(Duration::from_secs(2)).await;
    }
}

async fn listen_until_error(pool: &PgPool, signals: &Signals) -> Result<(), sqlx::Error> {
    let mut listener = PgListener::connect_with(pool).await?;
    listener.listen("comitia_changes_v1").await?;
    // LISTEN must take effect before the initial snapshot. Force another
    // check for waiters that started while connecting or reconnecting.
    wake(signals, None);
    loop {
        match listener.try_recv().await? {
            None => wake(signals, None), // SQLx reconnected and repeated LISTEN.
            Some(event) if event.payload() == "*" => wake(signals, None),
            Some(event) => {
                if let Ok(bucket) = event.payload().parse::<u8>() {
                    wake(signals, Some(bucket));
                }
            }
        }
    }
}
