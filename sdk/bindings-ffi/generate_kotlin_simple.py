#!/usr/bin/env python3

import subprocess
import sys
import os

def main():
    # Set up paths
    udl_file = "src/api.udl"
    library_path = "../../target/aarch64-linux-android/release/libmp_sdk_ffi.so"
    output_dir = "../platforms/android/src/main/kotlin"
    
    # Create output directory
    os.makedirs(output_dir, exist_ok=True)
    
    # Try to use uniffi-bindgen from the uniffi crate
    try:
        # First try: use uniffi-bindgen from PATH
        cmd = [
            "uniffi-bindgen", "generate",
            "--library", library_path,
            "--language", "kotlin",
            "--out-dir", output_dir,
            udl_file
        ]
        print(f"Running: {' '.join(cmd)}")
        result = subprocess.run(cmd, check=True, capture_output=True, text=True)
        print("Kotlin bindings generated successfully!")
        print(result.stdout)
        return True
    except (subprocess.CalledProcessError, FileNotFoundError) as e:
        print(f"uniffi-bindgen not found or failed: {e}")
    
    # Second try: use python uniffi-bindgen
    try:
        cmd = [
            "python", "-m", "uniffi_bindgen", "generate",
            "--library", library_path,
            "--language", "kotlin", 
            "--out-dir", output_dir,
            udl_file
        ]
        print(f"Running: {' '.join(cmd)}")
        result = subprocess.run(cmd, check=True, capture_output=True, text=True)
        print("Kotlin bindings generated successfully!")
        print(result.stdout)
        return True
    except (subprocess.CalledProcessError, FileNotFoundError) as e:
        print(f"Python uniffi-bindgen not found or failed: {e}")
    
    # Third try: use cargo run with uniffi_bindgen
    try:
        cmd = [
            "cargo", "run", "--bin", "uniffi_bindgen", "--",
            "generate",
            "--library", library_path,
            "--language", "kotlin",
            "--out-dir", output_dir,
            udl_file
        ]
        print(f"Running: {' '.join(cmd)}")
        result = subprocess.run(cmd, check=True, capture_output=True, text=True)
        print("Kotlin bindings generated successfully!")
        print(result.stdout)
        return True
    except subprocess.CalledProcessError as e:
        print(f"cargo run uniffi_bindgen failed: {e}")
        print(f"stderr: {e.stderr}")
    
    print("All binding generation methods failed")
    return False

if __name__ == "__main__":
    success = main()
    sys.exit(0 if success else 1)