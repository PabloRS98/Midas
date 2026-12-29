use std::io::Cursor;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Datelike;
use image::{ImageFormat, Rgba, RgbaImage};
use serde::Deserialize;

use crate::security::require_user;
use crate::state::AppState;

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 630;

#[derive(Debug, Deserialize)]
pub struct WrappedQuery {
    #[serde(default)]
    pub privacy: Option<String>,
}

/// `GET /wrapped.png` — Render a PNG summary card ("Midas Wrapped") with zero external font deps.
/// Pass `?privacy=1` for percentage-only / masked-amounts mode.
pub async fn wrapped_png(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<WrappedQuery>,
) -> Response {
    let uid = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };

    let privacy = matches!(
        q.privacy.as_deref().map(|s| s.trim().to_ascii_lowercase()),
        Some(ref v) if v == "1" || v == "true" || v == "yes"
    );

    let (user_name, asset_count, op_count, tx_count, total_value, total_income, total_expense) = {
        let conn = state.conn.lock().expect("db mutex poisoned");
        let name: String = conn
            .query_row("SELECT nombre FROM usuarios WHERE id = ?1", [uid], |r| {
                r.get(0)
            })
            .unwrap_or_else(|_| "MIDAS".to_string());
        let assets: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let ops: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM operations o JOIN assets a ON a.id = o.asset_id WHERE a.usuario_id = ?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let txs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM transactions WHERE usuario_id = ?1",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let net_worth: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(COALESCE(manual_value, COALESCE(quantity, 0) * COALESCE(current_price, 0))), 0)
                 FROM assets WHERE usuario_id = ?1 AND deleted_at IS NULL",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0.0);
        let income: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(ABS(amount)), 0) FROM transactions WHERE usuario_id = ?1 AND type = 'ingreso'",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0.0);
        let expense: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(ABS(amount)), 0) FROM transactions WHERE usuario_id = ?1 AND type = 'gasto'",
                [uid],
                |r| r.get(0),
            )
            .unwrap_or(0.0);
        (name, assets, ops, txs, net_worth, income, expense)
    };

    let year = chrono::Utc::now().year();
    let savings_rate = if total_income > 0.0 {
        (((total_income - total_expense) / total_income) * 100.0).clamp(-999.0, 100.0)
    } else {
        0.0
    };

    let img = render_wrapped_card(
        year,
        &user_name,
        &state.config.base_currency,
        asset_count,
        op_count,
        tx_count,
        total_value,
        savings_rate,
        privacy,
    );

    let mut buf = Cursor::new(Vec::new());
    if img.write_to(&mut buf, ImageFormat::Png).is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "PNG encoding failed").into_response();
    }

    let mut resp = (StatusCode::OK, buf.into_inner()).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[allow(clippy::too_many_arguments)]
fn render_wrapped_card(
    year: i32,
    user_name: &str,
    currency: &str,
    asset_count: i64,
    op_count: i64,
    tx_count: i64,
    total_value: f64,
    savings_rate: f64,
    privacy: bool,
) -> RgbaImage {
    let mut img = RgbaImage::new(WIDTH, HEIGHT);

    // Midnight gradient background.
    for y in 0..HEIGHT {
        let t = y as f32 / HEIGHT as f32;
        let r = (10.0 + t * 8.0) as u8;
        let g = (14.0 + t * 12.0) as u8;
        let b = (26.0 + t * 22.0) as u8;
        for x in 0..WIDTH {
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    let gold = Rgba([212, 175, 55, 255]);
    let gold_dim = Rgba([120, 98, 36, 255]);
    let card_bg = Rgba([20, 27, 45, 255]);
    let border = Rgba([46, 61, 92, 255]);
    let text_light = Rgba([241, 245, 249, 255]);
    let text_muted = Rgba([148, 163, 184, 255]);
    let emerald = Rgba([52, 211, 153, 255]);

    // Outer frame & top accent bar.
    fill_rect(&mut img, 0, 0, WIDTH, 8, gold);
    stroke_rect(&mut img, 32, 32, WIDTH - 64, HEIGHT - 64, 2, gold_dim);

    // Title.
    let title = format!("MIDAS WRAPPED {year}");
    draw_text(&mut img, 72, 74, &title, 6, gold);

    let subtitle = if privacy {
        format!(
            "PROFILE: {}  |  PRIVACY MODE",
            user_name.to_ascii_uppercase()
        )
    } else {
        format!(
            "PROFILE: {}  |  {}",
            user_name.to_ascii_uppercase(),
            currency
        )
    };
    draw_text(&mut img, 72, 134, &subtitle, 3, text_muted);

    // 4 metric cards.
    let net_worth_str = if privacy {
        "MASKED".to_string()
    } else {
        format!("{total_value:.0} {currency}")
    };
    let savings_str = format!("{savings_rate:.1}%");
    let assets_str = asset_count.to_string();
    let activity_str = format!("{op_count}/{tx_count}");

    let cards = [
        ("NET WORTH", net_worth_str.as_str(), gold),
        ("SAVINGS RATE", savings_str.as_str(), emerald),
        ("ASSETS", assets_str.as_str(), text_light),
        ("OPS / TXS", activity_str.as_str(), text_light),
    ];

    let card_w = 248u32;
    let card_h = 160u32;
    let gap = 24u32;
    let start_x = 72u32;
    let start_y = 200u32;

    for (i, (label, val, color)) in cards.iter().enumerate() {
        let cx = start_x + (i as u32) * (card_w + gap);
        fill_rect(&mut img, cx, start_y, card_w, card_h, card_bg);
        stroke_rect(&mut img, cx, start_y, card_w, card_h, 2, border);
        draw_text(&mut img, cx + 22, start_y + 28, label, 2, text_muted);
        let scale = if val.len() > 10 { 3 } else { 4 };
        draw_text(&mut img, cx + 22, start_y + 78, val, scale, *color);
    }

    // Savings rate progress bar.
    let bar_x = 72u32;
    let bar_y = 415u32;
    let bar_w = WIDTH - 144;
    let bar_h = 34u32;
    draw_text(
        &mut img,
        bar_x,
        bar_y - 30,
        "SAVINGS EFFICIENCY",
        2,
        text_muted,
    );
    fill_rect(&mut img, bar_x, bar_y, bar_w, bar_h, card_bg);
    stroke_rect(&mut img, bar_x, bar_y, bar_w, bar_h, 2, border);
    let pct = (savings_rate / 100.0).clamp(0.0, 1.0);
    let fill_w = ((bar_w - 4) as f64 * pct) as u32;
    if fill_w > 0 {
        fill_rect(&mut img, bar_x + 2, bar_y + 2, fill_w, bar_h - 4, emerald);
    }

    // Footer.
    let footer = if privacy {
        "SELF-HOSTED  |  PERCENTAGE-ONLY VIEW  |  MIDAS V2.0"
    } else {
        "SELF-HOSTED PERSONAL FINANCE  |  MIDAS V2.0"
    };
    draw_text(&mut img, 72, 540, footer, 2, text_muted);

    img
}

fn fill_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
    let x_end = (x + w).min(img.width());
    let y_end = (y + h).min(img.height());
    for py in y..y_end {
        for px in x..x_end {
            img.put_pixel(px, py, color);
        }
    }
}

fn stroke_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, t: u32, color: Rgba<u8>) {
    fill_rect(img, x, y, w, t, color);
    fill_rect(img, x, y + h.saturating_sub(t), w, t, color);
    fill_rect(img, x, y, t, h, color);
    fill_rect(img, x + w.saturating_sub(t), y, t, h, color);
}

fn draw_text(img: &mut RgbaImage, x: u32, y: u32, text: &str, scale: u32, color: Rgba<u8>) {
    let mut cx = x;
    for ch in text.chars() {
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row_idx, row_bits) in glyph.iter().enumerate() {
            for col in 0..5 {
                if (row_bits >> (4 - col)) & 1 == 1 {
                    fill_rect(
                        img,
                        cx + col * scale,
                        y + (row_idx as u32) * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
        cx += 6 * scale;
        if cx + 6 * scale >= img.width() {
            break;
        }
    }
}

/// Compact built-in 5x7 ASCII bitmap font (uppercase, digits, punctuation).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        ':' => [
            0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '%' => [
            0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011,
        ],
        '|' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        ' ' => [0; 7],
        _ => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
    }
}
