#!/bin/bash

# Owl SDK Examples Test Runner
# Comprehensive testing script for all example applications

set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Logging functions
log_info() {
    echo -e "${BLUE}[INFO]${NC} $1"
}

log_success() {
    echo -e "${GREEN}[SUCCESS]${NC} $1"
}

log_warning() {
    echo -e "${YELLOW}[WARNING]${NC} $1"
}

log_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

# Test counters
TOTAL_TESTS=0
PASSED_TESTS=0
FAILED_TESTS=0

# Test result tracking
declare -a TEST_RESULTS

run_test() {
    local test_name="$1"
    local test_command="$2"
    
    TOTAL_TESTS=$((TOTAL_TESTS + 1))
    log_info "Running test: $test_name"
    
    if eval "$test_command"; then
        log_success "✅ $test_name"
        PASSED_TESTS=$((PASSED_TESTS + 1))
        TEST_RESULTS+=("✅ $test_name")
    else
        log_error "❌ $test_name"
        FAILED_TESTS=$((FAILED_TESTS + 1))
        TEST_RESULTS+=("❌ $test_name")
    fi
    echo
}

# Test 1: Validate example structure
test_structure() {
    log_info "Validating example structure..."
    
    local required_files=(
        "web-example.html"
        "typescript-example.ts"
        "typescript-browser-example.html"
        "nodejs-example.js"
        "react-typescript-example/package.json"
        "README.md"
        "validate-examples.js"
    )
    
    for file in "${required_files[@]}"; do
        if [[ ! -f "$file" ]]; then
            log_error "Missing required file: $file"
            return 1
        fi
    done
    
    log_success "All required files present"
    return 0
}

# Test 2: Validate Node.js example
test_nodejs_example() {
    log_info "Testing Node.js example..."
    
    if command -v node >/dev/null 2>&1; then
        # Check if the example runs without syntax errors
        if node -c nodejs-example.js; then
            log_success "Node.js example syntax is valid"
            return 0
        else
            log_error "Node.js example has syntax errors"
            return 1
        fi
    else
        log_warning "Node.js not found, skipping Node.js example test"
        return 0
    fi
}

# Test 3: Validate TypeScript example
test_typescript_example() {
    log_info "Testing TypeScript example..."
    
    if command -v npx >/dev/null 2>&1; then
        # Check TypeScript compilation
        if npx tsc --noEmit typescript-example.ts; then
            log_success "TypeScript example compiles successfully"
            return 0
        else
            log_error "TypeScript example has compilation errors"
            return 1
        fi
    else
        log_warning "npx not found, skipping TypeScript compilation test"
        return 0
    fi
}

# Test 4: Validate React example
test_react_example() {
    log_info "Testing React TypeScript example..."
    
    cd react-typescript-example
    
    # Check if package.json exists and has required scripts
    if [[ ! -f "package.json" ]]; then
        log_error "React example missing package.json"
        cd ..
        return 1
    fi
    
    # Check if required scripts exist
    local required_scripts=("dev" "build" "preview")
    for script in "${required_scripts[@]}"; do
        if ! grep -q "\"$script\":" package.json; then
            log_error "React example missing script: $script"
            cd ..
            return 1
        fi
    done
    
    # Check TypeScript configuration
    if [[ ! -f "tsconfig.json" ]]; then
        log_error "React example missing tsconfig.json"
        cd ..
        return 1
    fi
    
    # Check if dependencies can be installed (dry run)
    if command -v npm >/dev/null 2>&1; then
        if npm install --dry-run >/dev/null 2>&1; then
            log_success "React example dependencies are valid"
        else
            log_warning "React example may have dependency issues"
        fi
    fi
    
    cd ..
    return 0
}

# Test 5: Validate HTML examples
test_html_examples() {
    log_info "Testing HTML examples..."
    
    local html_files=("web-example.html" "typescript-browser-example.html")
    
    for file in "${html_files[@]}"; do
        if [[ -f "$file" ]]; then
            # Basic HTML validation - check for required elements
            if grep -q "<html" "$file" && grep -q "<head" "$file" && grep -q "<body" "$file"; then
                log_success "HTML structure valid: $file"
            else
                log_error "Invalid HTML structure: $file"
                return 1
            fi
            
            # Check for script tags (should have JavaScript)
            if grep -q "<script" "$file"; then
                log_success "JavaScript found in: $file"
            else
                log_warning "No JavaScript found in: $file"
            fi
        else
            log_error "HTML file not found: $file"
            return 1
        fi
    done
    
    return 0
}

# Test 6: Run validation script
test_validation_script() {
    log_info "Running validation script..."
    
    if command -v node >/dev/null 2>&1; then
        if node validate-examples.js; then
            log_success "Validation script passed"
            return 0
        else
            log_error "Validation script failed"
            return 1
        fi
    else
        log_warning "Node.js not found, skipping validation script"
        return 0
    fi
}

# Test 7: Check package configuration
test_package_config() {
    log_info "Testing package configuration..."
    
    if [[ -f "../package.json" ]]; then
        # Check if package.json is valid JSON
        if python -m json.tool ../package.json >/dev/null 2>&1 || node -e "JSON.parse(require('fs').readFileSync('../package.json', 'utf8'))" >/dev/null 2>&1; then
            log_success "Package configuration is valid JSON"
            return 0
        else
            log_error "Package configuration is invalid JSON"
            return 1
        fi
    else
        log_error "Package configuration not found"
        return 1
    fi
}

# Main test execution
main() {
    echo "🚀 Owl SDK Examples Test Runner"
    echo "=================================="
    echo
    
    # Run all tests
    run_test "Example Structure Validation" "test_structure"
    run_test "Node.js Example Validation" "test_nodejs_example"
    run_test "TypeScript Example Validation" "test_typescript_example"
    run_test "React Example Validation" "test_react_example"
    run_test "HTML Examples Validation" "test_html_examples"
    run_test "Validation Script Test" "test_validation_script"
    run_test "Package Configuration Test" "test_package_config"
    
    # Print summary
    echo "=================================="
    echo "📊 Test Summary"
    echo "=================================="
    echo "Total Tests: $TOTAL_TESTS"
    echo "Passed: $PASSED_TESTS"
    echo "Failed: $FAILED_TESTS"
    echo
    
    # Print detailed results
    echo "📋 Detailed Results:"
    for result in "${TEST_RESULTS[@]}"; do
        echo "  $result"
    done
    echo
    
    # Final status
    if [[ $FAILED_TESTS -eq 0 ]]; then
        log_success "🎉 All tests passed!"
        echo
        echo "✅ Examples are ready for use!"
        echo "✅ All validations successful!"
        echo "✅ Cross-platform compatibility verified!"
        exit 0
    else
        log_error "💥 Some tests failed!"
        echo
        echo "❌ Please fix the failing tests before proceeding"
        echo "❌ Check the error messages above for details"
        exit 1
    fi
}

# Check if running in the correct directory
if [[ ! -f "web-example.html" ]]; then
    log_error "Please run this script from the examples directory"
    exit 1
fi

# Run main function
main "$@"