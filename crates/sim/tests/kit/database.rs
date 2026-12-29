//! PostgreSQL for one test program. The first run downloads it into the target directory.
#![allow(dead_code)]
use hl_server::postgres::Postgres;
use postgresql_embedded::{PostgreSQL, SettingsBuilder};
use std::path::Path;

pub struct Cluster {
    postgres: PostgreSQL,
    /// Dropped after `postgres`, which stops the server.
    _data: tempfile::TempDir,
}
impl Cluster {
    pub async fn start() -> Self {
        let exe = std::env::current_exe().unwrap();
        // Cargo marks its target directory with this file.
        let target =
            exe.ancestors().find(|d| d.join("CACHEDIR.TAG").exists()).map_or(std::env::temp_dir(), Path::to_owned);
        let installation = target.join("embedded-postgres");
        std::fs::create_dir_all(&installation).unwrap();
        let data = tempfile::tempdir().unwrap();
        let settings = SettingsBuilder::new()
            .installation_dir(&installation)
            .data_dir(data.path().join("data"))
            .password_file(data.path().join("password"))
            .host("127.0.0.1")
            .timeout(Some(std::time::Duration::from_secs(120)))
            .temporary(true)
            .config("fsync", "off")
            .build();
        let mut postgres = PostgreSQL::new(settings);
        postgres.setup().await.unwrap();
        postgres.start().await.unwrap();
        postgres.create_database("hl").await.unwrap();
        Self { postgres, _data: data }
    }
    pub fn url(&self) -> String {
        self.postgres.settings().url("hl")
    }
    pub async fn connect(&self) -> Postgres {
        match Postgres::connect(&self.url()).await {
            Ok(p) => p,
            Err(e) => panic!("{}", e.code),
        }
    }
}
