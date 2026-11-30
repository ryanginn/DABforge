//! `dabforge bridge`: the bridge at a transmitter (see dabforge-bridge), also in this program.

/// Runs the bridge until the program is stopped. `page`: where its status page listens.
pub fn run(opts: dabforge_bridge::Options, page: Option<String>) -> anyhow::Result<()> {
    dabforge_bridge::run(opts, page)?;
    Ok(())
}
