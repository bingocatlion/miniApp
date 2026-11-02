#!/bin/bash

# Owl SDK Flutter Example Runner
# This script sets up and runs the comprehensive Flutter example application

set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

echo -e "${BLUE}🚀 Owl SDK Flutter Example Runner${NC}"
echo "========================================"

# Check if Flutter is installed
if ! command -v flutter &> /dev/null; then
    echo -e "${RED}❌ Flutter is not installed or not in PATH${NC}"
    echo "Please install Flutter from https://flutter.dev/docs/get-started/install"
    exit 1
fi

# Check Flutter version
FLUTTER_VERSION=$(flutter --version | head -n 1 | cut -d ' ' -f 2)
echo -e "${GREEN}✅ Flutter version: $FLUTTER_VERSION${NC}"

# Check if we're in the right directory
if [ ! -f "pubspec.yaml" ]; then
    echo -e "${RED}❌ Not in Flutter project directory${NC}"
    echo "Please run this script from the example directory"
    exit 1
fi

# Clean previous builds
echo -e "${YELLOW}🧹 Cleaning previous builds...${NC}"
flutter clean

# Get dependencies
echo -e "${YELLOW}📦 Getting dependencies...${NC}"
flutter pub get

# Check for connected devices
echo -e "${YELLOW}📱 Checking for connected devices...${NC}"
DEVICES=$(flutter devices --machine | jq -r '.[].id' 2>/dev/null || echo "")

if [ -z "$DEVICES" ]; then
    echo -e "${YELLOW}⚠️  No devices connected. Available options:${NC}"
    flutter devices
    echo ""
    echo "To run on a specific platform:"
    echo "  flutter run -d chrome          # Web browser"
    echo "  flutter run -d macos           # macOS desktop"
    echo "  flutter run -d windows         # Windows desktop"
    echo "  flutter run -d linux           # Linux desktop"
    echo ""
    read -p "Press Enter to continue with default device selection..."
fi

# Run tests first
echo -e "${YELLOW}🧪 Running tests...${NC}"
if flutter test; then
    echo -e "${GREEN}✅ All tests passed!${NC}"
else
    echo -e "${YELLOW}⚠️  Some tests failed, but continuing with app launch${NC}"
fi

# Build and run the app
echo -e "${YELLOW}🏗️  Building and running the Flutter example...${NC}"
echo ""
echo -e "${BLUE}📋 Example Features:${NC}"
echo "  • 🔐 Authentication with form validation"
echo "  • 📁 File upload/download with progress tracking"
echo "  • 💬 Real-time messaging with WebSocket connection"
echo "  • 🎨 Modern Material Design 3 UI"
echo "  • 📊 Activity logging and error handling"
echo "  • 🔧 Platform-specific optimizations"
echo ""
echo -e "${GREEN}🎯 Use the tabs to explore different SDK features!${NC}"
echo ""

# Launch the app
if [ "$1" = "--release" ]; then
    echo -e "${YELLOW}🚀 Running in release mode...${NC}"
    flutter run --release
elif [ "$1" = "--profile" ]; then
    echo -e "${YELLOW}📊 Running in profile mode...${NC}"
    flutter run --profile
else
    echo -e "${YELLOW}🔧 Running in debug mode...${NC}"
    flutter run --debug
fi

echo -e "${GREEN}✅ Flutter example completed!${NC}"