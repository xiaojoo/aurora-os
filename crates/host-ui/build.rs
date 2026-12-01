//! Compile the desktop UI and embed its vector assets for the software renderer.

fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedForSoftwareRenderer);
    if let Err(error) = slint_build::compile_with_config("ui/main.slint", config) {
        eprintln!("Slint compilation failed: {error}");
        std::process::exit(1);
    }
}
