#!/usr/bin/env node

/**
 * Owl SDK Examples Validation Script
 * 
 * This script validates that all example applications are working correctly
 * and demonstrates comprehensive testing across different environments.
 */

const fs = require('fs').promises;
const path = require('path');

class ExampleValidator {
    constructor() {
        this.results = [];
        this.errors = [];
    }

    log(message, type = 'info') {
        const timestamp = new Date().toISOString();
        const prefix = type === 'error' ? '❌' : type === 'success' ? '✅' : 'ℹ️';
        console.log(`[${timestamp}] ${prefix} ${message}`);
        
        this.results.push({
            timestamp,
            type,
            message
        });
    }

    async validateFileExists(filePath, description) {
        try {
            await fs.access(filePath);
            this.log(`${description} exists: ${filePath}`, 'success');
            return true;
        } catch (error) {
            this.log(`${description} missing: ${filePath}`, 'error');
            this.errors.push(`Missing file: ${filePath}`);
            return false;
        }
    }

    async validateExampleStructure() {
        this.log('Validating example application structure...');
        
        const examples = [
            {
                name: 'Vanilla JavaScript Web Example',
                path: './web-example.html',
                required: true
            },
            {
                name: 'TypeScript Example',
                path: './typescript-example.ts',
                required: true
            },
            {
                name: 'TypeScript Browser Example',
                path: './typescript-browser-example.html',
                required: true
            },
            {
                name: 'Node.js Example',
                path: './nodejs-example.js',
                required: true
            },
            {
                name: 'React TypeScript Example',
                path: './react-typescript-example/package.json',
                required: true
            },
            {
                name: 'Web Media Engine Example',
                path: './media-engine-example.js',
                required: true
            },
            {
                name: 'Real ffmpeg.wasm Optional Validator',
                path: './validate-real-ffmpeg-wasm.js',
                required: true
            }
        ];

        let validCount = 0;
        for (const example of examples) {
            const exists = await this.validateFileExists(example.path, example.name);
            if (exists) validCount++;
        }

        this.log(`Example structure validation: ${validCount}/${examples.length} examples found`);
        return validCount === examples.length;
    }

    async validateMediaEngineExample() {
        this.log('Validating Web/WASM media engine example...');

        const checks = [
            {
                file: './media-engine-example.js',
                tokens: [
                    'createCustomEmojiMediaEngine',
                    'createFfmpegWasmFrameSequenceDecoder',
                    'createInMemoryMediaFrameStore',
                    'createObjectUrlMediaFrameStore',
                    'createFfmpegWasmVideoEditor',
                    'createFfmpegWasmCompositionEngine',
                    'createInMemoryMediaOutputStore',
                    'createOpfsMediaOutputStore',
                    'createLazyFfmpegWasmMediaEngine',
                    'registerCustomEmojiMediaEngine',
                    'decode_webm_frame_sequence',
                    'export_mp4',
                    'export_webm',
                    'frame_duration_ms',
                    'createWebMediaEngineCapabilityReport',
                    'validateWebMediaEngineCapabilityReport',
                    'createWebMediaEngineRunMetrics',
                    'assertWebMediaEngineRunMetrics'
                ]
            },
            {
                file: '../typescript/index.d.ts',
                tokens: [
                    'register_media_engine',
                    'enqueue_media_task_json',
                    'decode_cached_webm_frame_sequence_json',
                    'FfmpegWasmFrameSequenceDecoderOptions',
                    'FfmpegWasmVideoEditorOptions',
                    'MediaOutputStore',
                    'OpfsMediaOutputStoreOptions',
                    'ObjectUrlMediaFrameStoreOptions',
                    'WebMediaEngineCapabilityReport',
                    'WebMediaEngineRunMetrics'
                ]
            },
            {
                file: '../types/index.d.ts',
                tokens: [
                    'register_media_engine',
                    'enqueue_media_task_json',
                    'decode_cached_webm_frame_sequence_json',
                    'FfmpegWasmFrameSequenceDecoderOptions',
                    'FfmpegWasmVideoEditorOptions',
                    'MediaOutputStore',
                    'OpfsMediaOutputStoreOptions',
                    'ObjectUrlMediaFrameStoreOptions',
                    'WebMediaEngineCapabilityReport',
                    'WebMediaEngineRunMetrics'
                ]
            }
        ];

        let valid = true;
        for (const check of checks) {
            try {
                const content = await fs.readFile(check.file, 'utf8');
                for (const token of check.tokens) {
                    if (!content.includes(token)) {
                        this.log(`${check.file} missing token: ${token}`, 'error');
                        this.errors.push(`Missing token ${token} in ${check.file}`);
                        valid = false;
                    }
                }
            } catch (error) {
                this.log(`Media engine validation failed for ${check.file}: ${error.message}`, 'error');
                this.errors.push(`Media engine validation failed for ${check.file}: ${error.message}`);
                valid = false;
            }
        }

        if (valid) {
            this.log('Web/WASM media engine example is valid', 'success');
        }
        return valid;
    }

    async validateMediaEngineExampleBehavior() {
        this.log('Running Web/WASM media engine example behavior check...');

        try {
            const source = await fs.readFile('./media-engine-example.js', 'utf8');
            const moduleUrl = `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
            const media = await import(moduleUrl);

            const manifest = media.createCustomEmojiFrameSequenceManifest(
                'emoji-webm-fixture',
                ['wasm://media/emoji-webm-fixture/frame_000001.png'],
                33
            );
            if (
                manifest.source_file_id !== 'emoji-webm-fixture' ||
                manifest.frame_duration_ms !== 33 ||
                manifest.frames.length !== 1
            ) {
                throw new Error('manifest helper returned an invalid shape');
            }

            const engine = media.createCustomEmojiMediaEngine({
                async decodeWebmFrameSequence(request) {
                    return media.createCustomEmojiFrameSequenceManifest(
                        request.input.file_id,
                        [
                            'wasm://media/emoji-webm-fixture/frame_000001.png',
                            'wasm://media/emoji-webm-fixture/frame_000002.png'
                        ],
                        request.options?.fallback_frame_interval_ms || 33
                    );
                }
            });
            const resultJson = await engine(JSON.stringify({
                op: 'decode_webm_frame_sequence',
                input: { kind: 'cached_file', file_id: 'emoji-webm-fixture' },
                options: { max_frames: 2, fallback_frame_interval_ms: 40 }
            }));
            const result = JSON.parse(resultJson);
            if (
                result.source_file_id !== 'emoji-webm-fixture' ||
                result.frame_duration_ms !== 40 ||
                result.frames.length !== 2
            ) {
                throw new Error('media engine returned an invalid frame sequence manifest');
            }

            const fakeFfmpeg = {
                files: new Map(),
                commands: [],
                async writeFile(name, bytes) {
                    this.files.set(name, bytes);
                },
                async exec(args) {
                    this.commands.push(args);
                    this.files.set(args[args.length - 1], new Uint8Array([0, 0, 0, 24, 102, 116, 121, 112]));
                    this.files.set('/mp-media/emoji-webm-fixture/frame_000001.png', new Uint8Array([137, 80, 78, 71]));
                    this.files.set('/mp-media/emoji-webm-fixture/frame_000002.png', new Uint8Array([137, 80, 78, 71]));
                },
                async readFile(name) {
                    if (!this.files.has(name)) {
                        throw new Error(`missing file: ${name}`);
                    }
                    return this.files.get(name);
                }
            };
            const frameStore = media.createInMemoryMediaFrameStore();
            const ffmpegDecoder = media.createFfmpegWasmFrameSequenceDecoder({
                ffmpeg: fakeFfmpeg,
                async getInputBytes(fileId) {
                    if (fileId !== 'emoji-webm-fixture') {
                        throw new Error(`unexpected file id: ${fileId}`);
                    }
                    return new Uint8Array([0x1a, 0x45, 0xdf, 0xa3]);
                },
                frameStore,
                frameFileNames: ['frame_000001.png', 'frame_000002.png']
            });
            const ffmpegManifest = await ffmpegDecoder({
                op: 'decode_webm_frame_sequence',
                input: { kind: 'cached_file', file_id: 'emoji-webm-fixture' },
                options: { max_frames: 2, fallback_frame_interval_ms: 40 }
            });
            if (
                ffmpegManifest.source_file_id !== 'emoji-webm-fixture' ||
                ffmpegManifest.frame_duration_ms !== 40 ||
                ffmpegManifest.frames.length !== 2 ||
                !ffmpegManifest.frames[0].startsWith('memory://media/')
            ) {
                throw new Error('ffmpeg.wasm adapter returned an invalid frame sequence manifest');
            }
            if (!fakeFfmpeg.commands.some((args) => args.includes('-frames:v') && args.includes('2'))) {
                throw new Error('ffmpeg.wasm adapter did not pass max_frames to ffmpeg');
            }

            const capabilityReport = media.createWebMediaEngineCapabilityReport({
                browser: {
                    name: 'chromium',
                    version: '125.0',
                    webCodecs: {
                        VideoDecoder: true,
                        VideoEncoder: true,
                        ImageDecoder: true
                    }
                },
                ffmpegWasm: {
                    loaded: true,
                    coreVersion: '0.12.10',
                    codecs: ['h264', 'aac', 'vp9', 'opus'],
                    containers: ['mp4', 'webm', 'mov']
                }
            });
            media.validateWebMediaEngineCapabilityReport(capabilityReport, {
                requiredDecoders: ['h264', 'vp9'],
                requiredEncoders: ['h264'],
                requiredContainers: ['mp4', 'webm']
            });
            const unsupportedSafariReport = media.createWebMediaEngineCapabilityReport({
                browser: {
                    name: 'safari',
                    version: '17.4',
                    webCodecs: {
                        VideoDecoder: false,
                        VideoEncoder: false,
                        ImageDecoder: true
                    }
                },
                ffmpegWasm: {
                    loaded: true,
                    coreVersion: '0.12.10',
                    codecs: ['h264', 'aac'],
                    containers: ['mp4']
                }
            });
            try {
                media.validateWebMediaEngineCapabilityReport(unsupportedSafariReport, {
                    requiredDecoders: ['vp9'],
                    requiredContainers: ['webm']
                });
                throw new Error('capability validation unexpectedly accepted missing vp9/webm support');
            } catch (error) {
                if (!String(error.message).includes('missing decoder codec: vp9')) {
                    throw error;
                }
            }

            const runMetrics = media.createWebMediaEngineRunMetrics({
                op: 'extract_video_cover',
                engine: 'webcodecs',
                requested_time_ms: 1200,
                actual_time_ms: 1240,
                elapsed_ms: 180,
                output_bytes: 4096,
                peak_heap_bytes: 64 * 1024 * 1024
            });
            media.assertWebMediaEngineRunMetrics(runMetrics, {
                maxElapsedMs: 1000,
                maxPeakHeapBytes: 128 * 1024 * 1024,
                maxOutputBytes: 2 * 1024 * 1024,
                timeToleranceMs: 100
            });
            try {
                media.assertWebMediaEngineRunMetrics({
                    ...runMetrics,
                    actual_time_ms: 2500
                }, {
                    timeToleranceMs: 100
                });
                throw new Error('run metrics unexpectedly accepted excessive extraction drift');
            } catch (error) {
                if (!String(error.message).includes('actual_time_ms drift')) {
                    throw error;
                }
            }
            try {
                media.assertWebMediaEngineRunMetrics({
                    ...runMetrics,
                    peak_heap_bytes: 256 * 1024 * 1024
                }, {
                    maxPeakHeapBytes: 128 * 1024 * 1024
                });
                throw new Error('run metrics unexpectedly accepted excessive peak heap');
            } catch (error) {
                if (!String(error.message).includes('peak_heap_bytes')) {
                    throw error;
                }
            }

            const videoFfmpeg = {
                files: new Map(),
                commands: [],
                async writeFile(name, bytes) {
                    this.files.set(name, bytes);
                },
                async exec(args) {
                    this.commands.push(args);
                    const outputName = args[args.length - 1];
                    this.files.set(outputName, new Uint8Array([0, 0, 0, 24, 102, 116, 121, 112]));
                },
                async readFile(name) {
                    if (!this.files.has(name)) {
                        throw new Error(`missing video output: ${name}`);
                    }
                    return this.files.get(name);
                }
            };
            const outputStore = media.createInMemoryMediaOutputStore();
            const videoEditor = media.createFfmpegWasmVideoEditor({
                ffmpeg: videoFfmpeg,
                async getInputBytes(fileId) {
                    if (fileId !== 'editor-video') {
                        throw new Error(`unexpected editor file id: ${fileId}`);
                    }
                    return new Uint8Array([0, 0, 0, 24, 102, 116, 121, 112]);
                },
                outputStore
            });
            const mp4Export = await videoEditor({
                op: 'export_mp4',
                input: { kind: 'cached_file', file_id: 'editor-video' },
                options: { width: 160, height: 90 }
            });
            if (
                mp4Export.engine !== 'ffmpeg.wasm' ||
                mp4Export.output.container !== 'mp4' ||
                !mp4Export.output.local_path.startsWith('memory://media-output/') ||
                outputStore.listOutputs().length !== 1
            ) {
                throw new Error('ffmpeg.wasm video editor returned an invalid mp4 export result');
            }
            if (
                !videoFfmpeg.commands.some((args) =>
                    args.includes('-vf') &&
                    args.includes('scale=160:90') &&
                    args.includes('-movflags') &&
                    args.includes('+faststart')
                )
            ) {
                throw new Error('ffmpeg.wasm video editor did not build expected export_mp4 args');
            }

            const compositionOutputStore = media.createInMemoryMediaOutputStore();
            const compositionEngine = media.createFfmpegWasmCompositionEngine({
                ffmpeg: videoFfmpeg,
                async getInputBytes(fileId) {
                    if (fileId !== 'composition-video') {
                        throw new Error(`unexpected composition file id: ${fileId}`);
                    }
                    return new Uint8Array([0, 0, 0, 24, 102, 116, 121, 112]);
                },
                outputStore: compositionOutputStore
            });
            const compositionResult = JSON.parse(await compositionEngine.composeMedia(JSON.stringify({
                op: 'compose',
                timeline: {
                    tracks: [
                        {
                            id: 'video',
                            kind: 'video',
                            source: { kind: 'cached_file', file_id: 'composition-video' }
                        }
                    ]
                },
                output: { container: 'mp4', width: 160, height: 90 }
            })));
            if (
                compositionResult.engine !== 'ffmpeg.wasm' ||
                compositionResult.output_file_id.indexOf('composition-video__export_mp4_') !== 0 ||
                typeof compositionResult.output_bytes_base64 !== 'string' ||
                compositionResult.output_bytes_base64.length === 0
            ) {
                throw new Error('ffmpeg.wasm composition engine returned an invalid result');
            }

            const mockOpfsFiles = new Map();
            const mockOpfsDirectory = {
                async getDirectoryHandle() {
                    return this;
                },
                async getFileHandle(name) {
                    return {
                        async createWritable() {
                            return {
                                async write(bytes) {
                                    mockOpfsFiles.set(name, new Uint8Array(bytes));
                                },
                                async close() {}
                            };
                        },
                        async getFile() {
                            const bytes = mockOpfsFiles.get(name);
                            if (!bytes) {
                                throw new Error(`missing OPFS file: ${name}`);
                            }
                            return {
                                async arrayBuffer() {
                                    return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
                                }
                            };
                        }
                    };
                },
                async removeEntry(name) {
                    mockOpfsFiles.delete(name);
                }
            };
            const opfsStore = media.createOpfsMediaOutputStore({
                directoryName: 'validation-output',
                rootDirectory: mockOpfsDirectory
            });
            const opfsUri = await opfsStore.putOutput(
                'unsafe/id:composition.mp4',
                new Uint8Array([0, 0, 0, 24, 102, 116, 121, 112]),
                { mimeType: 'video/mp4' }
            );
            const opfsBytes = await opfsStore.getOutputBytes(opfsUri);
            if (
                opfsUri !== 'opfs://media-output/unsafe_id_composition.mp4' ||
                !(opfsBytes instanceof Uint8Array) ||
                opfsBytes.byteLength !== 8 ||
                opfsStore.listOutputs().length !== 1
            ) {
                throw new Error('OPFS media output store did not persist and read output bytes');
            }
            await opfsStore.clear();
            if (opfsStore.listOutputs().length !== 0 || mockOpfsFiles.size !== 0) {
                throw new Error('OPFS media output store did not clear output files');
            }

            let loadCount = 0;
            const lazyEngine = media.createLazyFfmpegWasmMediaEngine({
                async loadFfmpeg() {
                    loadCount += 1;
                    return fakeFfmpeg;
                },
                async getInputBytes() {
                    return new Uint8Array([0x1a, 0x45, 0xdf, 0xa3]);
                },
                frameStore: media.createInMemoryMediaFrameStore(),
                frameFileNames: ['frame_000001.png', 'frame_000002.png']
            });
            const lazyResultOne = JSON.parse(await lazyEngine(JSON.stringify({
                op: 'decode_webm_frame_sequence',
                input: { kind: 'cached_file', file_id: 'emoji-webm-fixture' },
                options: { max_frames: 2, fallback_frame_interval_ms: 33 }
            })));
            const lazyResultTwo = JSON.parse(await lazyEngine(JSON.stringify({
                op: 'probe',
                input: { kind: 'cached_file', file_id: 'emoji-webm-fixture' }
            })));
            const lazyExport = JSON.parse(await lazyEngine(JSON.stringify({
                op: 'export_webm',
                input: { kind: 'cached_file', file_id: 'emoji-webm-fixture' },
                options: { width: 160, height: 90 }
            })));
            if (
                loadCount !== 1 ||
                lazyResultOne.frames.length !== 2 ||
                lazyResultTwo.engine !== 'wasm-js-media-engine' ||
                lazyExport.output.container !== 'webm'
            ) {
                throw new Error('lazy ffmpeg.wasm media engine did not cache the loaded engine');
            }

            const revokedUrls = [];
            let objectUrlSeq = 0;
            const objectUrlStore = media.createObjectUrlMediaFrameStore({
                createObjectURL() {
                    objectUrlSeq += 1;
                    return `blob:mock-frame-${objectUrlSeq}`;
                },
                revokeObjectURL(url) {
                    revokedUrls.push(url);
                }
            });
            await objectUrlStore.putFrame('emoji-webm-fixture', 'frame_000001.png', new Uint8Array([137, 80, 78, 71]));
            await objectUrlStore.putFrame('emoji-webm-fixture', 'frame_000002.png', new Uint8Array([137, 80, 78, 71]));
            if (objectUrlStore.listFrames().length !== 2) {
                throw new Error('object URL frame store did not retain frame URLs');
            }
            objectUrlStore.revokeAll();
            if (revokedUrls.length !== 2 || objectUrlStore.listFrames().length !== 0) {
                throw new Error('object URL frame store did not revoke all frame URLs');
            }

            this.log('Web/WASM media engine example behavior is valid', 'success');
            return true;
        } catch (error) {
            this.log(`Media engine behavior validation failed: ${error.message}`, 'error');
            this.errors.push(`Media engine behavior validation failed: ${error.message}`);
            return false;
        }
    }

    async validateReactExample() {
        this.log('Validating React TypeScript example...');
        
        const reactFiles = [
            './react-typescript-example/package.json',
            './react-typescript-example/tsconfig.json',
            './react-typescript-example/vite.config.ts',
            './react-typescript-example/src/App.tsx',
            './react-typescript-example/src/hooks/useSDK.tsx',
            './react-typescript-example/src/components/AuthSection.tsx',
            './react-typescript-example/src/components/FileSection.tsx',
            './react-typescript-example/src/components/MessagingSection.tsx',
            './react-typescript-example/src/components/StorageSection.tsx',
            './react-typescript-example/src/components/StatsSection.tsx',
            './react-typescript-example/src/components/LogSection.tsx'
        ];

        let validCount = 0;
        for (const file of reactFiles) {
            const exists = await this.validateFileExists(file, 'React component');
            if (exists) validCount++;
        }

        this.log(`React example validation: ${validCount}/${reactFiles.length} files found`);
        return validCount === reactFiles.length;
    }

    async validateScopedHistoryExamples() {
        this.log('Validating scoped WASM history example usage...');

        const files = [
            './typescript-example.ts',
            './nodejs-example.js',
            './web-example.html',
            './react-typescript-example/src/components/MessagingSection.tsx'
        ];
        let valid = true;
        const staleCall = /get_message_history\s*\(\s*(?:10|20|[A-Za-z_$][\w$]*)\s*\)/;

        for (const file of files) {
            try {
                const content = await fs.readFile(file, 'utf8');
                if (staleCall.test(content)) {
                    this.log(`${file} uses unscoped get_message_history(...)`, 'error');
                    this.errors.push(`Unscoped get_message_history call in ${file}`);
                    valid = false;
                }
                if (!content.includes('get_message_history') || !content.includes('peerUserId')) {
                    this.log(`${file} does not document scoped peer history usage`, 'error');
                    this.errors.push(`Missing scoped peer history usage in ${file}`);
                    valid = false;
                }
            } catch (error) {
                this.log(`Scoped history validation failed for ${file}: ${error.message}`, 'error');
                this.errors.push(`Scoped history validation failed for ${file}: ${error.message}`);
                valid = false;
            }
        }

        if (valid) {
            this.log('Scoped WASM history example usage is valid', 'success');
        }
        return valid;
    }

    async validateProtocolRuntimeAppIdDocs() {
        this.log('Validating WASM protocol runtime app_id documentation...');

        const repoRoot = path.resolve(__dirname, '..');
        const files = [
            path.join(repoRoot, 'README.md'),
            path.join(repoRoot, 'types/index.d.ts'),
            path.join(repoRoot, 'typescript/index.d.ts'),
            path.join(repoRoot, 'pkg/mp_sdk_wasm.d.ts'),
            path.join(repoRoot, 'pkg-bundler/mp_sdk_wasm.d.ts'),
            path.join(repoRoot, 'pkg-web/mp_sdk_wasm.d.ts'),
            path.join(repoRoot, 'pkg-nodejs/mp_sdk_wasm.d.ts'),
            path.join(repoRoot, 'pkg-no-modules/mp_sdk_wasm.d.ts')
        ];
        let valid = true;

        for (const file of files) {
            try {
                const content = await fs.readFile(file, 'utf8');
                if (!content.includes('configure_protocol_runtime_with_app_id')) {
                    this.log(`${file} missing configure_protocol_runtime_with_app_id`, 'error');
                    this.errors.push(`Missing WASM app_id runtime config in ${file}`);
                    valid = false;
                }
                if (file.endsWith('.d.ts')) {
                    if (content.includes('configure_protocol_runtime_with_app_id(user_id: string, access_token: string, server_url: string | null | undefined, app_id: number)')) {
                        this.log(`${file} declares configure_protocol_runtime_with_app_id app_id as number`, 'error');
                        this.errors.push(`WASM app_id runtime config must use bigint in ${file}`);
                        valid = false;
                    }
                    if (!content.includes('configure_protocol_runtime_with_app_id(user_id: string, access_token: string, server_url: string | null | undefined, app_id: bigint)')) {
                        this.log(`${file} missing bigint app_id signature for configure_protocol_runtime_with_app_id`, 'error');
                        this.errors.push(`Missing bigint WASM app_id runtime config signature in ${file}`);
                        valid = false;
                    }
                }
            } catch (error) {
                this.log(`Protocol runtime app_id validation failed for ${file}: ${error.message}`, 'error');
                this.errors.push(`Protocol runtime app_id validation failed for ${file}: ${error.message}`);
                valid = false;
            }
        }

        if (valid) {
            this.log('WASM protocol runtime app_id documentation is valid', 'success');
        }
        return valid;
    }

    async validatePackageConfiguration() {
        this.log('Validating package configuration...');
        
        try {
            const packagePath = '../package.json';
            const packageContent = await fs.readFile(packagePath, 'utf8');
            const packageJson = JSON.parse(packageContent);
            
            // Check required fields
            const requiredFields = ['name', 'version', 'main', 'types', 'exports'];
            const missingFields = requiredFields.filter(field => !packageJson[field]);
            
            if (missingFields.length === 0) {
                this.log('Package configuration is valid', 'success');
                return true;
            } else {
                this.log(`Package missing fields: ${missingFields.join(', ')}`, 'error');
                return false;
            }
        } catch (error) {
            this.log(`Package validation failed: ${error.message}`, 'error');
            return false;
        }
    }

    async generateReport() {
        this.log('Generating validation report...');
        
        const report = {
            timestamp: new Date().toISOString(),
            summary: {
                total: this.results.length,
                success: this.results.filter(r => r.type === 'success').length,
                errors: this.results.filter(r => r.type === 'error').length,
                info: this.results.filter(r => r.type === 'info').length
            },
            results: this.results,
            errors: this.errors
        };

        try {
            await fs.writeFile('validation-report.json', JSON.stringify(report, null, 2));
            this.log('Validation report saved to validation-report.json', 'success');
        } catch (error) {
            this.log(`Failed to save report: ${error.message}`, 'error');
        }

        return report;
    }

    async run() {
        this.log('Starting Owl SDK Examples Validation');
        this.log('==========================================');
        
        const validations = [
            await this.validateExampleStructure(),
            await this.validateReactExample(),
            await this.validateScopedHistoryExamples(),
            await this.validateProtocolRuntimeAppIdDocs(),
            await this.validatePackageConfiguration(),
            await this.validateMediaEngineExample(),
            await this.validateMediaEngineExampleBehavior()
        ];

        const allValid = validations.every(v => v);
        
        this.log('==========================================');
        if (allValid) {
            this.log('All validations passed! ✅', 'success');
        } else {
            this.log('Some validations failed! ❌', 'error');
        }

        const report = await this.generateReport();
        
        return {
            success: allValid,
            report
        };
    }
}

// Run validation if this is the main module
if (require.main === module) {
    const validator = new ExampleValidator();
    validator.run().then(result => {
        process.exit(result.success ? 0 : 1);
    }).catch(error => {
        console.error('Validation failed:', error);
        process.exit(1);
    });
}

module.exports = ExampleValidator;
