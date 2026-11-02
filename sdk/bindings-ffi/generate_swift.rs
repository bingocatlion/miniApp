use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Generating Swift bindings...");
    
    // Create output directory
    let output_dir = "../platforms/ios/Sources/MpSdk";
    fs::create_dir_all(output_dir)?;
    
    // Use uniffi to generate bindings from the UDL file
    let udl_path = "./src/api.udl";
    
    // Generate Swift bindings using uniffi scaffolding
    // In UniFFI 0.28, generate_scaffolding only takes the UDL file path
    uniffi::generate_scaffolding(udl_path)?;
    
    println!("Swift bindings generated successfully!");
    println!("Output directory: {}", output_dir);
    
    Ok(())
}