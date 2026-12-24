//! Timing of CreateMonitoredItems against the per-subscription capacity check.
//! Run with `cargo test --release -p async-opcua --test integration capacity_bench -- --ignored --nocapture`.
//! The variants are interleaved per iteration so drift hits all of them equally.

use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use opcua::{
    server::bench_support::CAPACITY_VARIANT,
    types::{MonitoredItemCreateRequest, NodeId, StatusCode, TimestampsToReturn, VariableId},
};
use opcua_client::{IdentityToken, Session};
use opcua_crypto::SecurityPolicy;
use opcua_types::MessageSecurityMode;

use crate::utils::{default_server, ChannelNotifications, Tester};

const VARIANTS: [u8; 5] = [0, 1, 2, 3, 4];

fn batch(n: usize) -> Vec<MonitoredItemCreateRequest> {
    let id: NodeId = VariableId::Server_ServerStatus_CurrentTime.into();
    (0..n).map(|_| id.clone().into()).collect()
}

async fn setup(limit: usize) -> (Tester, std::sync::Arc<Session>, u32) {
    let mut server = default_server();
    server.limits_mut().subscriptions.max_monitored_items_per_sub = limit;
    server.limits_mut().operational.max_monitored_items_per_call = 100_000;
    let mut tester = Tester::new(server, false).await;
    let session = tester
        .connect_and_wait(
            SecurityPolicy::None,
            MessageSecurityMode::None,
            IdentityToken::Anonymous,
        )
        .await
        .unwrap();
    let (notifs, _data, _) = ChannelNotifications::new();
    let sub = session
        .create_subscription(Duration::from_secs(60), 100, 20, 0, 0, true, notifs)
        .await
        .unwrap();
    (tester, session, sub)
}

fn stats(mut v: Vec<u128>) -> (u128, u128) {
    v.sort_unstable();
    (v[v.len() / 2], v[(v.len() * 95 / 100).min(v.len() - 1)])
}

#[tokio::test]
#[ignore]
async fn capacity_bench() {
    println!("scenario,batch,variant,median_ns_call,p95_ns_call,median_ns_item,created,rejected,faulted");
    for &n in &[1usize, 10, 100, 1000, 10_000, 50_000] {
        let iters = match n {
            1 => 600,
            10 => 400,
            100 => 200,
            1000 => 60,
            10_000 => 15,
            _ => 6,
        };
        for scenario in ["all_fit", "half_fit", "none_fit"] {
            if scenario == "half_fit" && n < 2 {
                continue;
            }
            let limit = match scenario {
                "all_fit" => 1_000_000,
                "half_fit" => n / 2,
                _ => 5,
            };
            let (_t, session, sub) = setup(limit).await;
            if scenario == "none_fit" {
                // Fill the subscription once; it is never emptied again.
                CAPACITY_VARIANT.store(1, Ordering::Relaxed);
                let r = session
                    .create_monitored_items(sub, TimestampsToReturn::Both, batch(5))
                    .await
                    .unwrap();
                assert!(r.iter().all(|i| i.result.status_code == StatusCode::Good));
            }
            let mut samples: Vec<Vec<u128>> = vec![Vec::new(); VARIANTS.len()];
            let mut last = vec![(0usize, 0usize, false); VARIANTS.len()];
            let warm = iters / 10;
            let mut rng = 0x2545f4914f6cdd1du64;
            for it in 0..iters + warm {
                // Fresh random order per iteration, so no variant always follows the same one.
                let mut order: Vec<usize> = (0..VARIANTS.len()).collect();
                for i in (1..order.len()).rev() {
                    rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    order.swap(i, ((rng >> 33) as usize) % (i + 1));
                }
                for vi in order {
                    let v = VARIANTS[vi];
                    CAPACITY_VARIANT.store(v, Ordering::Relaxed);
                    let req = batch(n);
                    let t0 = Instant::now();
                    let res = session
                        .create_monitored_items(sub, TimestampsToReturn::Both, req)
                        .await;
                    let dt = t0.elapsed().as_nanos();
                    if it >= warm {
                        samples[vi].push(dt);
                    }
                    match res {
                        Ok(items) => {
                            let ids: Vec<u32> = items
                                .iter()
                                .filter(|i| i.result.status_code.is_good())
                                .map(|i| i.result.monitored_item_id)
                                .collect();
                            let rej = items
                                .iter()
                                .filter(|i| {
                                    i.result.status_code == StatusCode::BadTooManyMonitoredItems
                                })
                                .count();
                            last[vi] = (ids.len(), rej, false);
                            if scenario != "none_fit" && !ids.is_empty() {
                                session.delete_monitored_items(sub, &ids).await.unwrap();
                            }
                        }
                        Err(_) => last[vi] = (0, 0, true),
                    }
                }
            }
            if n == 50_000 {
                let hwm = std::fs::read_to_string("/proc/self/status")
                    .unwrap_or_default()
                    .lines()
                    .find(|l| l.starts_with("VmHWM"))
                    .unwrap_or("")
                    .to_string();
                println!("# {scenario} 50000 process (server+client) {hwm}");
            }
            for (vi, &v) in VARIANTS.iter().enumerate() {
                let (med, p95) = stats(samples[vi].clone());
                println!(
                    "{scenario},{n},V{v},{med},{p95},{},{},{},{}",
                    med / n as u128,
                    last[vi].0,
                    last[vi].1,
                    last[vi].2
                );
            }
        }
    }
}

/// The per-call limit is what rejects here, and must behave the same in every variant.
#[tokio::test]
#[ignore]
async fn capacity_bench_per_call_rejects() {
    let (_t, session, sub) = setup(1_000_000).await;
    // Setup raised the per-call limit; this server keeps the default of 1000.
    drop((session, sub));
    let mut server = default_server();
    server.limits_mut().subscriptions.max_monitored_items_per_sub = 1_000_000;
    let mut tester = Tester::new(server, false).await;
    let session = tester
        .connect_and_wait(SecurityPolicy::None, MessageSecurityMode::None, IdentityToken::Anonymous)
        .await
        .unwrap();
    let (notifs, _d, _) = ChannelNotifications::new();
    let sub = session
        .create_subscription(Duration::from_secs(60), 100, 20, 0, 0, true, notifs)
        .await
        .unwrap();
    for &v in &VARIANTS {
        CAPACITY_VARIANT.store(v, Ordering::Relaxed);
        let t0 = Instant::now();
        let e = session
            .create_monitored_items(sub, TimestampsToReturn::Both, batch(1001))
            .await
            .unwrap_err();
        println!("per_call_rejects,1001,V{v},{}ns,{:?}", t0.elapsed().as_nanos(), e.status());
    }
}
