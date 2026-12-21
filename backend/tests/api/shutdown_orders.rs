use reqwest::Client;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use std::{process::Stdio, time::Duration};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::{sleep, timeout},
};
use uuid::Uuid;
use super::{
    common::JWT_SECRET,
    db_state, seed_sku, session, stock_of,
};

async fn wait_port(port: u16, expected_open: bool) {
    timeout(Duration::from_secs(5), async {
        loop {
            let open = TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok();

            if open == expected_open {
                break;
            }

            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("server port did not reach expected state");
}

async fn start_server(port: u16) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_backend"))
        .env(
            "DATABASE_URL",
            std::env::var("TEST_DATABASE_URL").unwrap(),
        )
        .env("JWT_SECRET", JWT_SECRET)
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("cannot start backend");

    wait_port(port, true).await;
    assert!(child.try_wait().unwrap().is_none());

    child
}

async fn terminate(child: &Child) {
    let status = Command::new("/bin/kill")
        .arg("-TERM")
        .arg(child.id().unwrap().to_string())
        .status()
        .await
        .unwrap();

    assert!(status.success());
}

#[ignore]
#[tokio::test]
async fn stopped_order_can_be_retried_after_restart() {
    let state = db_state().await;
    let database_url = std::env::var("TEST_DATABASE_URL").unwrap();

    let client = Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();

    for committed in [true, false] {
        let key = format!("shutdown-{}", Uuid::new_v4());

        let customer = session(
            &state,
            &format!("{key}@example.test"),
            "customer",
        )
        .await;

        let (sku_id, warehouse_id) =
            seed_sku(&state.pool, -1, 1, 10).await;

        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();

        let url = format!("http://127.0.0.1:{port}/orders");
        let mut server = start_server(port).await;

        let body = json!({
            "idempotency_key": &key,
            "items": [{
                "sku_id": sku_id,
                "warehouse_id": warehouse_id,
                "quantity": 2
            }]
        });

        // отдельное соединение: основной тестовый pool имеет max_connections=1.
        let mut lock_connection =
            PgConnection::connect(&database_url).await.unwrap();

        let mut lock = lock_connection.begin().await.unwrap();

        let blocker_pid: i32 =
            sqlx::query_scalar("SELECT pg_backend_pid()")
                .fetch_one(&mut *lock)
                .await
                .unwrap();

        sqlx::query(
            "LOCK TABLE order_items IN ACCESS EXCLUSIVE MODE",
        )
        .execute(&mut *lock)
        .await
        .unwrap();

        let request = client
            .post(&url)
            .bearer_auth(&customer.token)
            .json(&body);

        let first = tokio::spawn(async move {
            request.send().await
        });

        // ожидание блокировки INSERT позиций заказа
        timeout(Duration::from_secs(5), async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                    r#"
                    SELECT EXISTS (
                        SELECT 1
                        FROM pg_stat_activity
                        WHERE $1 = ANY(pg_blocking_pids(pid))
                          AND query LIKE '%INSERT INTO order_items%'
                    )
                    "#,
                )
                .bind(blocker_pid)
                .fetch_one(&state.pool)
                .await
                .unwrap();

                if waiting {
                    break;
                }

                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("order did not reach the controlled blocking point");

        terminate(&server).await;
        wait_port(port, false).await;

        let mut lock = Some(lock);

        if committed {
            // разрешение заказу завершиться в пределах graceful shutdown
            lock.take().unwrap().rollback().await.unwrap();
        }

        let exit = timeout(
            Duration::from_secs(14),
            server.wait(),
        )
        .await
        .expect("backend did not exit within shutdown budget")
        .unwrap();

        assert_eq!(exit.success(), committed);

        if let Some(lock) = lock {
            // После принудительного завершения разрешаем PostgreSQL
            // обработать оборванное соединение и откатить транзакцию.
            lock.rollback().await.unwrap();
        }

        // Первый ответ намеренно не используем для восстановления результата.
        let _ = first.await.unwrap();

        // FOR UPDATE также дожидается освобождения строки старой транзакцией.
        let stock_before_retry: i32 = timeout(
            Duration::from_secs(5),
            sqlx::query_scalar(
                r#"
                SELECT available_quantity
                FROM stock
                WHERE sku_id = $1 AND warehouse_id = $2
                FOR UPDATE
                "#,
            )
            .bind(sku_id)
            .bind(warehouse_id)
            .fetch_one(&state.pool),
        )
        .await
        .expect("old transaction still holds stock lock")
        .unwrap();

        let order_before_retry: Option<Uuid> = sqlx::query_scalar(
            r#"
            SELECT id FROM orders
            WHERE customer_id = $1 AND idempotency_key = $2
            "#,
        )
        .bind(customer.user_id)
        .bind(&key)
        .fetch_optional(&state.pool)
        .await
        .unwrap();

        assert_eq!(order_before_retry.is_some(), committed);
        assert_eq!(stock_before_retry, if committed { 8 } else { 10 });

        let mut restarted = start_server(port).await;

        let response = client
            .post(&url)
            .bearer_auth(&customer.token)
            .json(&body)
            .send()
            .await
            .unwrap();

        assert_eq!(
            response.status().as_u16(),
            if committed { 200 } else { 201 }
        );

        let order: Value = response.json().await.unwrap();

        if let Some(id) = order_before_retry {
            assert_eq!(order["id"], json!(id));
        }

        assert_eq!(order["items"].as_array().unwrap().len(), 1);
        assert_eq!(order["items"][0]["quantity"], json!(2));

        let replay = client
            .post(&url)
            .bearer_auth(&customer.token)
            .json(&body)
            .send()
            .await
            .unwrap();

        assert_eq!(replay.status().as_u16(), 200);
        assert_eq!(replay.json::<Value>().await.unwrap(), order);

        let count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(*) FROM orders
            WHERE customer_id = $1 AND idempotency_key = $2
            "#,
        )
        .bind(customer.user_id)
        .bind(&key)
        .fetch_one(&state.pool)
        .await
        .unwrap();

        assert_eq!(count, 1);
        assert_eq!(
            stock_of(&state.pool, sku_id, warehouse_id).await,
            8
        );

        terminate(&restarted).await;

        let exit = timeout(
            Duration::from_secs(14),
            restarted.wait(),
        )
        .await
        .unwrap()
        .unwrap();

        assert!(exit.success());
    }

    state.pool.close().await;
}