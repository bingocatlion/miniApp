use std::env;
use std::path::PathBuf;
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Get the current directory
    let current_dir = env::current_dir()?;
    println!("Current directory: {:?}", current_dir);
    
    // Set up paths
    let udl_file = current_dir.join("src/api.udl");
    let library_path = current_dir.join("../../target/release/libmp_sdk_ffi.dylib");
    let output_dir = current_dir.join("../platforms/android/src/main/kotlin");
    
    println!("UDL file: {:?}", udl_file);
    println!("Library path: {:?}", library_path);
    println!("Output directory: {:?}", output_dir);
    
    // Create output directory
    fs::create_dir_all(&output_dir)?;
    
    // Check if files exist
    if !udl_file.exists() {
        return Err(format!("UDL file not found: {:?}", udl_file).into());
    }
    
    if !library_path.exists() {
        return Err(format!("Library not found: {:?}", library_path).into());
    }
    
    // Use uniffi to generate bindings
    println!("Generating Kotlin bindings...");
    
    // Read the UDL file
    let udl_content = fs::read_to_string(&udl_file)?;
    println!("UDL content length: {} bytes", udl_content.len());
    
    // Try to use uniffi's generate function
    use uniffi_bindgen::{generate_bindings, BindingGeneratorConfig};
    
    let config = BindingGeneratorConfig::default();
    
    generate_bindings(
        &udl_file,
        Some(&library_path),
        vec!["kotlin".to_string()],
        Some(&output_dir),
        None,
        &config,
        false,
    )?;
    
    println!("Kotlin bindings generated successfully in: {:?}", output_dir);
    
    Ok(())
}