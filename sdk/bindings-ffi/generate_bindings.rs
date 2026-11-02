use std::env;
use std::process::Command;
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    
    if args.len() < 2 {
        eprintln!("Usage: generate_bindings <language> [output_dir]");
        eprintln!("Languages: kotlin, swift");
        return Ok(());
    }
    
    let language = &args[1];
    let output_dir = if args.len() > 2 {
        &args[2]
    } else {
        match language.as_str() {
            "kotlin" => "../platforms/android/src/main/kotlin",
            "swift" => "../platforms/ios/Sources/MpSdk",
            _ => {
                eprintln!("Unknown language: {}", language);
                return Ok(());
            }
        }
    };
    
    // Create output directory
    fs::create_dir_all(output_dir)?;
    
    match language.as_str() {
        "kotlin" => {
            println!("Generating Kotlin bindings...");
            
            let output = Command::new("cargo")
                .args(&[
                    "run", 
                    "--bin", "uniffi-bindgen", 
                    "generate", 
                    "--library", "target/debug/libmp_sdk_ffi.so",
                    "--language", "kotlin",
                    "--out-dir", output_dir
                ])
                .output()?;
            
            if !output.status.success() {
                eprintln!("Failed to generate Kotlin bindings:");
                eprintln!("{}", String::from_utf8_lossy(&output.stderr));
                return Err("Kotlin binding generation failed".into());
            }
            
            println!("Kotlin bindings generated in: {}", output_dir);
        }
        "swift" => {
            println!("Generating Swift bindings...");
            
            let output = Command::new("cargo")
                .args(&[
                    "run", 
                    "--bin", "uniffi-bindgen", 
                    "generate", 
                    "--library", "target/debug/libmp_sdk_ffi.a",
                    "--language", "swift",
                    "--out-dir", output_dir
                ])
                .output()?;
            
            if !output.status.success() {
                eprintln!("Failed to generate Swift bindings:");
                eprintln!("{}", String::from_utf8_lossy(&output.stderr));
                return Err("Swift binding generation failed".into());
            }
            
            println!("Swift bindings generated in: {}", output_dir);
        }
        _ => {
            eprintln!("Unsupported language: {}", language);
            return Ok(());
        }
    }
    
    println!("Bindings generated successfully!");
    Ok(())
}