/**
 * Webpack configuration for Owl SDK WASM bindings
 * Provides compatibility with various bundlers and environments
 */

const path = require('path');

module.exports = {
  entry: './pkg/mp_sdk_wasm.js',
  mode: 'production',
  output: {
    path: path.resolve(__dirname, 'dist'),
    filename: 'mp-sdk.js',
    library: {
      name: 'MpSdk',
      type: 'umd',
      export: 'default'
    },
    globalObject: 'this'
  },
  resolve: {
    extensions: ['.js', '.wasm'],
    fallback: {
      // Node.js polyfills for browser environments
      "fs": false,
      "path": false,
      "crypto": false,
      "stream": false,
      "buffer": false,
      "util": false
    }
  },
  module: {
    rules: [
      {
        test: /\.wasm$/,
        type: 'webassembly/async'
      },
      {
        test: /\.js$/,
        exclude: /node_modules/,
        use: {
          loader: 'babel-loader',
          options: {
            presets: [
              ['@babel/preset-env', {
                targets: {
                  browsers: ['> 1%', 'last 2 versions', 'not dead']
                }
              }]
            ]
          }
        }
      }
    ]
  },
  experiments: {
    asyncWebAssembly: true,
    topLevelAwait: true
  },
  optimization: {
    minimize: true,
    sideEffects: false
  },
  externals: {
    // Don't bundle these dependencies
    'fs': 'fs',
    'path': 'path'
  },
  performance: {
    maxAssetSize: 2 * 1024 * 1024, // 2MB
    maxEntrypointSize: 2 * 1024 * 1024, // 2MB
    hints: 'warning'
  }
};