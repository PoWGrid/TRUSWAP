use std::io::{stdout, Write};
use super::types::TuiState;

pub fn render_tui(st: &TuiState) {
    let uptime = st.start_time.elapsed().as_secs();
    let hours = uptime / 3600;
    let mins = (uptime % 3600) / 60;
    let secs = uptime % 60;

    let width = 76;
    let inner_width = 74;

    let mut out = String::with_capacity(4096);
    // Zero-flicker cursor home
    out.push_str("\x1b[H");

    let border_top = format!("╭{}╮\x1b[K\n", "─".repeat(width));
    let border_div = format!("├{}┤\x1b[K\n", "─".repeat(width));
    let border_bot = format!("╰{}╯\x1b[K\n", "─".repeat(width));

    out.push_str(&border_top);
    out.push_str(&box_row(
        &format!(
            "\x1b[1;36m► POWGRID TRUSWAP ($TRU) CROSS-CHAIN P2P ATOMIC RUNNER v{}\x1b[0m",
            env!("CARGO_PKG_VERSION")
        ),
        inner_width,
    ));

    // UI URL (full width so single-use ?init_token=... is never truncated)
    out.push_str(&box_row(
        &format!("\x1b[90mWeb UI:\x1b[0m \x1b[1;33m{}\x1b[0m", st.ui_url),
        inner_width,
    ));
    out.push_str(&box_row(
        &format!(
            "\x1b[90mUptime  :\x1b[0m \x1b[1;37m{:02}:{:02}:{:02}\x1b[0m",
            hours, mins, secs
        ),
        inner_width,
    ));

    out.push_str(&border_div);
    out.push_str(&box_row(
        "\x1b[1;35mCROSS-CHAIN NETWORKS & P2P DAEMON STATUS\x1b[0m",
        inner_width,
    ));

    // Node RPC & Base contract
    let tru_status = if st.tru_p2p_peers > 0 {
        format!(
            "\x1b[90mTRU (P2P):\x1b[0m \x1b[1;32m● Online ({} peers)\x1b[0m \x1b[90m(#{})",
            st.tru_p2p_peers, st.tru_block
        )
    } else if st.tru_block > 0 {
        format!(
            "\x1b[90mTRU (P2P):\x1b[0m \x1b[1;33m● Syncing (0 peers)\x1b[0m \x1b[90m(#{})",
            st.tru_block
        )
    } else {
        "\x1b[90mTRU (P2P):\x1b[0m \x1b[1;33m● Connecting (0 peers)\x1b[0m".to_string()
    };

    out.push_str(&two_col_row(
        &tru_status,
        42,
        &format!("\x1b[90m{}:\x1b[0m \x1b[1;32m● WATCHING\x1b[0m", st.network_name),
        inner_width,
    ));

    let short_base = abbreviate_chars(&st.base_contract, 8, 6, 14);

    out.push_str(&two_col_row(
        "\x1b[90mTRU Mode:\x1b[0m \x1b[1;36mP2P SPV\x1b[0m",
        42,
        &format!("\x1b[90mBaseHTLC    :\x1b[0m \x1b[36m{}\x1b[0m", short_base),
        inner_width,
    ));

    out.push_str(&two_col_row(
        "\x1b[90mProtocol:\x1b[0m \x1b[1;36mHTLC Script\x1b[0m",
        40,
        &format!(
            "\x1b[90mWebSocket   :\x1b[0m \x1b[1;32m● {} Active\x1b[0m",
            st.ws_clients_count
        ),
        inner_width,
    ));

    out.push_str(&border_div);
    out.push_str(&box_row(
        "\x1b[1;33mTRU VAULT & ORDERBOOK TELEMETRY\x1b[0m",
        inner_width,
    ));

    let tru_coins = crate::core::units::atoms_to_tru(st.tru_balance_atoms);
    let short_vault = abbreviate_chars(&st.tru_vault_addr, 10, 4, 16);

    out.push_str(&two_col_row(
        &format!("\x1b[90mVault Bal:\x1b[0m \x1b[1;33m{:.8} TRU\x1b[0m", tru_coins),
        40,
        &format!("\x1b[90mVault Addr  :\x1b[0m \x1b[36m{}\x1b[0m", short_vault),
        inner_width,
    ));

    out.push_str(&two_col_row(
        &format!(
            "\x1b[90mBase Bids:\x1b[0m \x1b[1;32m{} Active Orders\x1b[0m",
            st.base_orders_count
        ),
        40,
        &format!(
            "\x1b[90mTRU Asks    :\x1b[0m \x1b[1;37m{} Active Orders\x1b[0m",
            st.tru_orders_count
        ),
        inner_width,
    ));

    out.push_str(&two_col_row(
        "\x1b[90mHTLC Rate:\x1b[0m \x1b[1;37mDynamic (P2P Market)\x1b[0m",
        40,
        "\x1b[90mSettlement  :\x1b[0m \x1b[1;32mTrustless P2P Atomic\x1b[0m",
        inner_width,
    ));

    out.push_str(&border_div);
    out.push_str(&box_row(
        "\x1b[1;36mLIVE EVENT LOG (Latest Activity)\x1b[0m",
        inner_width,
    ));

    let ev_vec: Vec<&String> = st.events.iter().rev().take(6).collect();
    for i in 0..6 {
        if let Some(ev) = ev_vec.get(i) {
            out.push_str(&box_row(&truncate_visible(ev, inner_width), inner_width));
        } else {
            out.push_str(&box_row("\x1b[90m...\x1b[0m", inner_width));
        }
    }

    out.push_str(&border_bot);
    let display_url = st.ui_url.trim();
    if display_url.is_empty() {
        out.push_str("  \x1b[90m[Press CTRL+C to exit]\x1b[0m\x1b[K\n");
    } else {
        out.push_str(&format!(
            "  \x1b[90m[Open {} in browser to trade | Press CTRL+C to exit]\x1b[0m\x1b[K\n",
            display_url
        ));
    }
    out.push_str("\x1b[J");

    print!("{}", out);
    stdout().flush().ok();
}

fn abbreviate_chars(s: &str, head: usize, tail: usize, min_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() >= min_chars && head + tail < chars.len() {
        let prefix: String = chars[..head].iter().collect();
        let suffix: String = chars[chars.len() - tail..].iter().collect();
        format!("{}...{}", prefix, suffix)
    } else {
        s.to_string()
    }
}

fn visible_len(s: &str) -> usize {
    let mut len = 0;
    let mut in_esc = false;
    for c in s.chars() {
        if c == '\x1b' {
            in_esc = true;
        } else if in_esc {
            if c == 'm' {
                in_esc = false;
            }
        } else {
            len += 1;
        }
    }
    len
}

fn truncate_visible(s: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut current_width = 0;
    let mut in_esc = false;
    for c in s.chars() {
        if c == '\x1b' {
            in_esc = true;
            out.push(c);
        } else if in_esc {
            out.push(c);
            if c == 'm' {
                in_esc = false;
            }
        } else if current_width < max_width {
            out.push(c);
            current_width += 1;
        } else {
            break;
        }
    }
    out.push_str("\x1b[0m");
    out
}

fn box_row(content: &str, inner_width: usize) -> String {
    let vlen = visible_len(content);
    let padding = inner_width.saturating_sub(vlen);
    format!("│ {}{} │\x1b[K\n", content, " ".repeat(padding))
}

fn two_col_row(left: &str, left_col_width: usize, right: &str, inner_width: usize) -> String {
    let l_vlen = visible_len(left);
    let l_pad = if l_vlen < left_col_width { left_col_width - l_vlen } else { 2 };
    let r_vlen = visible_len(right);
    let total_used = l_vlen.saturating_add(l_pad).saturating_add(r_vlen);
    let r_pad = inner_width.saturating_sub(total_used);
    format!("│ {}{}{}{} │\x1b[K\n", left, " ".repeat(l_pad), right, " ".repeat(r_pad))
}

