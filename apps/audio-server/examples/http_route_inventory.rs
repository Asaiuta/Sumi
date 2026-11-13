fn main() -> Result<(), serde_json::Error> {
    println!(
        "{}",
        serde_json::to_string_pretty(&lyne_audio_server::server::http_contracts::inventory())?
    );
    Ok(())
}
