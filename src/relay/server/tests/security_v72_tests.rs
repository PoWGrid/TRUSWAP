use std::sync::Arc;

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{canonical_take_message, pubkey_to_eth_address, sign_personal_message};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    RelayBroadcastEvent, RelayOrder, RelayOrderSide, TakeOrderPayload,
};
use crate::relay::server::handle_take_order;
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

#[tokio::test]
async fn test_take_invalid_tru_pubkey_does_not_leak_tentative_allocation() {
    let cfg = Config::default();
    let orderbook = HotOrderbookState::new();
    let guard = ConnectionGuard::new(100);
    let utxo_guard = UtxoGuard::new();
    let base_watcher = BaseWatcher::new(&cfg);
    let solana_watcher = SolanaWatcher::new(&cfg);
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));

    let ctx = RelayServerContext {
        orderbook: orderbook.clone(),
        guard,
        utxo_guard,
        base_watcher,
        solana_watcher,
        mode_str: "Test".to_string(),
        block_scanner,
    };

    let secp = secp256k1::Secp256k1::new();
    let priv_bytes = [0x42u8; 32];
    let sk = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
    let pk = secp256k1::PublicKey::from_secret_key(&secp, &sk);
    let taker_base = pubkey_to_eth_address(&pk);

    let taker_tru_kp = crate::core::keys::generate_keypair();
    let taker_tru = taker_tru_kp.address.clone();
    let mismatched_pk = hex::encode(crate::core::keys::generate_keypair().pub_key);

    let order_id = "11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff".to_string();
    let future_tl = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
        + 14400;
    let order = RelayOrder {
        order_id: order_id.clone(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: future_tl,
        maker_tru_address: crate::core::keys::generate_keypair().address.clone(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(order).await;

    let dom = crate::relay::crypto::default_relay_domain(false);
    let msg = canonical_take_message(&order_id, &taker_base, &taker_tru, &dom);
    let sig_base = sign_personal_message(&msg, &priv_bytes).unwrap();
    let sig_tru = crate::relay::crypto::sign_tru_message(&msg, &taker_tru_kp.priv_key).unwrap();

    let payload = TakeOrderPayload {
        order_id,
        taker_base_address: taker_base.clone(),
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: taker_tru,
        taker_tru_pubkey: Some(mismatched_pk),
        signature_base: Some(sig_base),
        signature_solana: None,
        signature_tru: Some(sig_tru),
    };

    let res = handle_take_order(&ctx, payload).await.map_err(|e| *e);
    assert!(
        matches!(res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TRU_PUBKEY"),
        "Expected INVALID_TRU_PUBKEY error, got {:?}",
        res
    );
    assert_eq!(
        orderbook.get_taker_allocated_usdc_atomic(&taker_base, 300).await,
        0,
        "Rejected take must not leak tentative allocation"
    );
}
