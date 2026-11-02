#!/usr/bin/env node

/**
 * Bundle size checker for Owl SDK WASM bindings
 * Ensures the bundle meets the < 2MB gzipped requirement
 */

import fs from 'fs';
import path from 'path';
import zlib from 'zlib';
import { fileURLToPath } from 'url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

const MAX_SIZE_BYTES = 2 * 1024 * 1024; // 2MB
const TARGETS = ['web', 'nodejs', 'bundler', 'no-modules'];

function formatSize(bytes) {
  if (bytes === 0) return '0 Bytes';
  const k = 1024;
  const sizes = ['Bytes', 'KB', 'MB', 'GB'];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return parseFloat((bytes / Math.pow(k, i)).toFixed(2)) + ' ' + sizes[i];
}

function checkFileSize(filePath, target) {
  if (!fs.existsSync(filePath)) {
    console.warn(`⚠️  Warning: ${filePath} does not exist for target ${target}`);
    return { exists: false };
  }

  const stats = fs.statSync(filePath);
  const fileBuffer = fs.readFileSync(filePath);
  const gzippedBuffer = zlib.gzipSync(fileBuffer);
  
  const originalSize = stats.size;
  const gzippedSize = gzippedBuffer.length;
  const compressionRatio = ((originalSize - gzippedSize) / originalSize * 100).toFixed(1);
  
  const meetsRequirement = gzippedSize <= MAX_SIZE_BYTES;
  
  return {
    exists: true,
    originalSize,
    gzippedSize,
    compressionRatio,
    meetsRequirement
  };
}

function main() {
  console.log('🔍 Checking bundle sizes...\n');
  
  let allPassed = true;
  const results = [];
  
  for (const target of TARGETS) {
    const wasmPath = path.join(__dirname, '..', `pkg-${target}`, 'mp_sdk_wasm_bg.wasm');
    const jsPath = path.join(__dirname, '..', `pkg-${target}`, 'mp_sdk_wasm.js');
    
    console.log(`📦 Target: ${target}`);
    
    // Check WASM file
    const wasmResult = checkFileSize(wasmPath, target);
    if (wasmResult.exists) {
      console.log(`   WASM: ${formatSize(wasmResult.originalSize)} → ${formatSize(wasmResult.gzippedSize)} (${wasmResult.compressionRatio}% compression)`);
      
      if (wasmResult.meetsRequirement) {
        console.log(`   ✅ WASM size OK (under 2MB gzipped)`);
      } else {
        console.log(`   ❌ WASM size exceeds 2MB gzipped limit`);
        allPassed = false;
      }
    }
    
    // Check JS file
    const jsResult = checkFileSize(jsPath, target);
    if (jsResult.exists) {
      console.log(`   JS:   ${formatSize(jsResult.originalSize)} → ${formatSize(jsResult.gzippedSize)} (${jsResult.compressionRatio}% compression)`);
    }
    
    // Calculate total size
    if (wasmResult.exists && jsResult.exists) {
      const totalGzipped = wasmResult.gzippedSize + jsResult.gzippedSize;
      const totalOriginal = wasmResult.originalSize + jsResult.originalSize;
      const totalCompressionRatio = ((totalOriginal - totalGzipped) / totalOriginal * 100).toFixed(1);
      
      console.log(`   Total: ${formatSize(totalOriginal)} → ${formatSize(totalGzipped)} (${totalCompressionRatio}% compression)`);
      
      if (totalGzipped <= MAX_SIZE_BYTES) {
        console.log(`   ✅ Total size OK (under 2MB gzipped)`);
      } else {
        console.log(`   ❌ Total size exceeds 2MB gzipped limit`);
        allPassed = false;
      }
      
      results.push({
        target,
        totalOriginal,
        totalGzipped,
        meetsRequirement: totalGzipped <= MAX_SIZE_BYTES
      });
    }
    
    console.log('');
  }
  
  // Summary
  console.log('📊 Summary:');
  console.log(`   Size limit: ${formatSize(MAX_SIZE_BYTES)} (gzipped)`);
  
  const passedTargets = results.filter(r => r.meetsRequirement).length;
  const totalTargets = results.length;
  
  console.log(`   Targets passed: ${passedTargets}/${totalTargets}`);
  
  if (allPassed) {
    console.log('   ✅ All targets meet size requirements');
    process.exit(0);
  } else {
    console.log('   ❌ Some targets exceed size requirements');
    console.log('\n💡 Suggestions to reduce bundle size:');
    console.log('   - Enable more aggressive optimization in Cargo.toml');
    console.log('   - Use wasm-opt with -Oz flag');
    console.log('   - Remove unused features');
    console.log('   - Consider code splitting for large features');
    process.exit(1);
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main();
}

export { checkFileSize, formatSize };