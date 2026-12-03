//! Fetch and print the authenticated QFEX single-stock universe.
use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let symbols = tr_data::QfexClient::new().fetch_single_stock_symbols().await?;
    println!("QFEX single-stock symbols: {}", symbols.len());
    for symbol in symbols {
        println!("{symbol}");
    }
    Ok(())
}
