use std::{path::Path, str::FromStr};

use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};

use crate::models::{CreateInstanceRequest, InstanceRecord};

pub async fn connect_and_migrate(database_path: &str) -> anyhow::Result<SqlitePool> {
    if let Some(parent) = Path::new(database_path).parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let dsn = format!("sqlite://{database_path}");
    let options = SqliteConnectOptions::from_str(&dsn)?
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS instances (
          id TEXT PRIMARY KEY,
          name TEXT NOT NULL,
          port INTEGER,
          cwd TEXT NOT NULL,
          auto_start INTEGER NOT NULL DEFAULT 0,
          active_conversation_id TEXT,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL
        );
        "#,
    )
    .execute(&pool)
    .await?;

    if let Err(err) = sqlx::query("ALTER TABLE instances ADD COLUMN active_conversation_id TEXT")
        .execute(&pool)
        .await
    {
        let msg = err.to_string();
        if !msg.contains("duplicate column name") {
            return Err(err.into());
        }
    }

    Ok(pool)
}

pub async fn list_instances(pool: &SqlitePool) -> anyhow::Result<Vec<InstanceRecord>> {
    let rows = sqlx::query_as::<_, InstanceRecord>(
        r#"
        SELECT id, name, port, cwd, auto_start, active_conversation_id, created_at, updated_at
        FROM instances
        ORDER BY id
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_instance(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<InstanceRecord>> {
    let row = sqlx::query_as::<_, InstanceRecord>(
        r#"
        SELECT id, name, port, cwd, auto_start, active_conversation_id, created_at, updated_at
        FROM instances
        WHERE id = ?
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn insert_instance(
    pool: &SqlitePool,
    req: &CreateInstanceRequest,
) -> anyhow::Result<InstanceRecord> {
    let now = chrono_like_now();
    let auto_start = req.auto_start.unwrap_or(false) as i64;
    sqlx::query(
        r#"
        INSERT INTO instances (id, name, port, cwd, auto_start, active_conversation_id, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&req.id)
    .bind(&req.name)
    .bind(req.port.map(i64::from))
    .bind(&req.cwd)
    .bind(auto_start)
    .bind(Option::<String>::None)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    let created = get_instance(pool, &req.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("failed to fetch inserted instance"))?;
    Ok(created)
}

pub async fn delete_instance(pool: &SqlitePool, id: &str) -> anyhow::Result<u64> {
    let affected = sqlx::query("DELETE FROM instances WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected();
    Ok(affected)
}

pub async fn set_active_conversation(
    pool: &SqlitePool,
    id: &str,
    conversation_id: &str,
) -> anyhow::Result<()> {
    let now = chrono_like_now();
    sqlx::query(
        r#"
        UPDATE instances
        SET active_conversation_id = ?, updated_at = ?
        WHERE id = ?
        "#,
    )
    .bind(conversation_id)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

fn chrono_like_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    ts.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn can_insert_and_list_instances() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("connect");

        sqlx::query(
            r#"
            CREATE TABLE instances (
              id TEXT PRIMARY KEY,
              name TEXT NOT NULL,
              port INTEGER,
              cwd TEXT NOT NULL,
              auto_start INTEGER NOT NULL DEFAULT 0,
              active_conversation_id TEXT,
              created_at TEXT NOT NULL,
              updated_at TEXT NOT NULL
            );
            "#,
        )
        .execute(&pool)
        .await
        .expect("create");

        let req = CreateInstanceRequest {
            id: "node-a".to_string(),
            name: "Node A".to_string(),
            port: Some(18081),
            cwd: "C:/tmp".to_string(),
            auto_start: Some(false),
        };
        let inserted = insert_instance(&pool, &req).await.expect("insert");
        assert_eq!(inserted.id, "node-a");

        let all = list_instances(&pool).await.expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].port, Some(18081));
    }
}
