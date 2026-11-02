#!/bin/bash

# Owl SDK Android Test Runner
# 
# This script runs all Android tests for the Owl SDK
# Tests Requirements 10.2, 10.6

set -e

# Colors for output
GREEN='\033[0;32m'
RED='\033[0;31m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

echo -e "${GREEN}Owl SDK Android Test Runner${NC}"
echo "=================================="

# Check if we're in the right directory
if [ ! -f "build.gradle.kts" ]; then
    echo -e "${RED}Error: Must be run from the Android platform directory${NC}"
    exit 1
fi

# Function to run tests and capture results
run_test_suite() {
    local test_type=$1
    local gradle_task=$2
    local description=$3
    
    echo -e "\n${YELLOW}Running $description...${NC}"
    echo "Command: ./gradlew $gradle_task"
    
    if ./gradlew $gradle_task --info; then
        echo -e "${GREEN}✓ $description passed${NC}"
        return 0
    else
        echo -e "${RED}✗ $description failed${NC}"
        return 1
    fi
}

# Initialize test results
unit_tests_passed=false
instrumentation_tests_passed=false

# Run unit tests
echo -e "\n${YELLOW}=== Unit Tests ===${NC}"
if run_test_suite "unit" "test" "Unit Tests"; then
    unit_tests_passed=true
fi

# Check if Android emulator or device is available for instrumentation tests
echo -e "\n${YELLOW}Checking for Android device/emulator...${NC}"
if adb devices | grep -q "device$"; then
    echo -e "${GREEN}Android device/emulator found${NC}"
    
    # Run instrumentation tests
    echo -e "\n${YELLOW}=== Instrumentation Tests ===${NC}"
    if run_test_suite "instrumentation" "connectedAndroidTest" "Instrumentation Tests"; then
        instrumentation_tests_passed=true
    fi
else
    echo -e "${YELLOW}No Android device/emulator found. Skipping instrumentation tests.${NC}"
    echo "To run instrumentation tests:"
    echo "1. Start an Android emulator, or"
    echo "2. Connect an Android device with USB debugging enabled"
    instrumentation_tests_passed="skipped"
fi

# Generate test report
echo -e "\n${YELLOW}=== Test Results Summary ===${NC}"
echo "=============================="

if [ "$unit_tests_passed" = true ]; then
    echo -e "${GREEN}✓ Unit Tests: PASSED${NC}"
else
    echo -e "${RED}✗ Unit Tests: FAILED${NC}"
fi

if [ "$instrumentation_tests_passed" = true ]; then
    echo -e "${GREEN}✓ Instrumentation Tests: PASSED${NC}"
elif [ "$instrumentation_tests_passed" = "skipped" ]; then
    echo -e "${YELLOW}⚠ Instrumentation Tests: SKIPPED${NC}"
else
    echo -e "${RED}✗ Instrumentation Tests: FAILED${NC}"
fi

# Check overall result
if [ "$unit_tests_passed" = true ] && ([ "$instrumentation_tests_passed" = true ] || [ "$instrumentation_tests_passed" = "skipped" ]); then
    echo -e "\n${GREEN}🎉 Overall Result: SUCCESS${NC}"
    
    # Display test reports location
    echo -e "\n${YELLOW}Test Reports:${NC}"
    echo "Unit Tests: build/reports/tests/testDebugUnitTest/index.html"
    if [ "$instrumentation_tests_passed" = true ]; then
        echo "Instrumentation Tests: build/reports/androidTests/connected/index.html"
    fi
    
    exit 0
else
    echo -e "\n${RED}❌ Overall Result: FAILURE${NC}"
    
    echo -e "\n${YELLOW}Troubleshooting:${NC}"
    echo "1. Check test reports in build/reports/"
    echo "2. Ensure all dependencies are properly configured"
    echo "3. Verify JNI libraries are built and copied"
    echo "4. Check that Kotlin bindings are generated"
    
    exit 1
fi