import React, { useState, useRef, useCallback } from 'react'
import { Upload, Download, Trash2, File, FolderOpen, X } from 'lucide-react'
import { useSDK } from '../hooks/useSDK'
import { format_file_size, generate_uuid } from '@mp/sdk-wasm'

interface UploadedFile {
  id: string
  name: string
  size: number
  uploadTime: Date
}

const FileSection: React.FC = () => {
  const { fileManager, addLog } = useSDK()
  const [selectedFile, setSelectedFile] = useState<File | null>(null)
  const [uploadProgress, setUploadProgress] = useState(0)
  const [downloadProgress, setDownloadProgress] = useState(0)
  const [isUploading, setIsUploading] = useState(false)
  const [isDownloading, setIsDownloading] = useState(false)
  const [uploadedFiles, setUploadedFiles] = useState<UploadedFile[]>([])
  const [downloadFileId, setDownloadFileId] = useState('')
  const [cacheSize, setCacheSize] = useState(0)
  const [isDragOver, setIsDragOver] = useState(false)
  const fileInputRef = useRef<HTMLInputElement>(null)
  const currentUploadId = useRef<string | null>(null)

  const updateCacheSize = async () => {
    if (!fileManager) return
    try {
      const size = await fileManager.get_cache_size()
      setCacheSize(size)
    } catch (error) {
      addLog('error', `Failed to get cache size: ${error}`)
    }
  }

  React.useEffect(() => {
    updateCacheSize()
  }, [fileManager])

  const handleFileSelect = (file: File) => {
    setSelectedFile(file)
    addLog('info', `Selected file: ${file.name} (${format_file_size(file.size)})`)
  }

  const handleFileInputChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0]
    if (file) {
      handleFileSelect(file)
    }
  }

  const handleDragOver = useCallback((event: React.DragEvent) => {
    event.preventDefault()
    setIsDragOver(true)
  }, [])

  const handleDragLeave = useCallback((event: React.DragEvent) => {
    event.preventDefault()
    setIsDragOver(false)
  }, [])

  const handleDrop = useCallback((event: React.DragEvent) => {
    event.preventDefault()
    setIsDragOver(false)
    
    const files = Array.from(event.dataTransfer.files)
    if (files.length > 0) {
      handleFileSelect(files[0])
    }
  }, [])

  const handleUpload = async () => {
    if (!fileManager || !selectedFile) return

    setIsUploading(true)
    setUploadProgress(0)
    currentUploadId.current = generate_uuid()

    try {
      const fileData = new Uint8Array(await selectedFile.arrayBuffer())
      
      const progressCallback = (current: number, total: number) => {
        const percentage = (current / total) * 100
        setUploadProgress(percentage)
        addLog('info', `Upload progress: ${percentage.toFixed(1)}%`)
      }

      addLog('info', `Starting upload: ${selectedFile.name}`)
      const fileId = await fileManager.upload_large_file(
        fileData,
        selectedFile.name,
        progressCallback
      )

      const uploadedFile: UploadedFile = {
        id: fileId,
        name: selectedFile.name,
        size: selectedFile.size,
        uploadTime: new Date(),
      }

      setUploadedFiles(prev => [...prev, uploadedFile])
      setDownloadFileId(fileId)
      addLog('success', `File uploaded successfully! File ID: ${fileId}`)
      await updateCacheSize()

    } catch (error) {
      addLog('error', `Upload failed: ${error}`)
    } finally {
      setIsUploading(false)
      setUploadProgress(0)
      currentUploadId.current = null
    }
  }

  const handleCancelUpload = async () => {
    if (!fileManager || !currentUploadId.current) return

    try {
      await fileManager.cancel_operation(currentUploadId.current)
      addLog('info', 'Upload cancelled')
      setIsUploading(false)
      setUploadProgress(0)
    } catch (error) {
      addLog('error', `Failed to cancel upload: ${error}`)
    }
  }

  const handleDownload = async (fileId?: string) => {
    if (!fileManager) return
    
    const targetFileId = fileId || downloadFileId
    if (!targetFileId) {
      addLog('error', 'Please enter a file ID or select an uploaded file')
      return
    }

    setIsDownloading(true)
    setDownloadProgress(0)

    try {
      const progressCallback = (current: number, total: number) => {
        const percentage = (current / total) * 100
        setDownloadProgress(percentage)
        addLog('info', `Download progress: ${percentage.toFixed(1)}%`)
      }

      addLog('info', `Starting download: ${targetFileId}`)
      const fileData = await fileManager.download_file(targetFileId, progressCallback)

      // Create download link
      const blob = new Blob([fileData])
      const url = URL.createObjectURL(blob)
      const a = document.createElement('a')
      a.href = url
      a.download = `downloaded_file_${targetFileId}`
      document.body.appendChild(a)
      a.click()
      document.body.removeChild(a)
      URL.revokeObjectURL(url)

      addLog('success', `File downloaded successfully (${format_file_size(fileData.length)})`)
      await updateCacheSize()

    } catch (error) {
      addLog('error', `Download failed: ${error}`)
    } finally {
      setIsDownloading(false)
      setDownloadProgress(0)
    }
  }

  const handleClearCache = async () => {
    if (!fileManager) return

    try {
      await fileManager.clear_cache()
      addLog('success', 'File cache cleared successfully')
      await updateCacheSize()
    } catch (error) {
      addLog('error', `Failed to clear cache: ${error}`)
    }
  }

  const removeUploadedFile = (fileId: string) => {
    setUploadedFiles(prev => prev.filter(f => f.id !== fileId))
    if (downloadFileId === fileId) {
      setDownloadFileId('')
    }
  }

  return (
    <div className="section">
      <h3>
        <Upload size={20} />
        File Management
      </h3>
      
      <div className="grid">
        <div>
          <h4>File Upload</h4>
          
          <div
            className={`file-drop-zone ${isDragOver ? 'drag-over' : ''}`}
            onDragOver={handleDragOver}
            onDragLeave={handleDragLeave}
            onDrop={handleDrop}
            onClick={() => fileInputRef.current?.click()}
          >
            <FolderOpen size={48} color="#666" />
            <p>
              {selectedFile ? (
                <>
                  <strong>{selectedFile.name}</strong><br />
                  {format_file_size(selectedFile.size)}
                </>
              ) : (
                <>
                  Click to select a file or drag and drop<br />
                  <small>Any file type supported</small>
                </>
              )}
            </p>
          </div>
          
          <input
            ref={fileInputRef}
            type="file"
            onChange={handleFileInputChange}
            style={{ display: 'none' }}
          />
          
          {uploadProgress > 0 && (
            <div className="progress-bar">
              <div 
                className="progress-fill" 
                style={{ width: `${uploadProgress}%` }}
              />
            </div>
          )}
          
          <div className="form-group">
            <button
              className="button"
              onClick={handleUpload}
              disabled={!selectedFile || isUploading}
            >
              <Upload size={16} />
              {isUploading ? `Uploading... ${uploadProgress.toFixed(1)}%` : 'Upload File'}
            </button>
            
            {isUploading && (
              <button
                className="button danger"
                onClick={handleCancelUpload}
              >
                <X size={16} />
                Cancel
              </button>
            )}
          </div>
        </div>
        
        <div>
          <h4>File Download</h4>
          
          <div className="form-group">
            <label htmlFor="fileId">File ID</label>
            <input
              id="fileId"
              type="text"
              value={downloadFileId}
              onChange={(e) => setDownloadFileId(e.target.value)}
              placeholder="Enter file ID to download"
            />
          </div>
          
          {downloadProgress > 0 && (
            <div className="progress-bar">
              <div 
                className="progress-fill" 
                style={{ width: `${downloadProgress}%` }}
              />
            </div>
          )}
          
          <div className="form-group">
            <button
              className="button"
              onClick={() => handleDownload()}
              disabled={!downloadFileId || isDownloading}
            >
              <Download size={16} />
              {isDownloading ? `Downloading... ${downloadProgress.toFixed(1)}%` : 'Download File'}
            </button>
          </div>
        </div>
      </div>
      
      <div>
        <h4>Uploaded Files</h4>
        {uploadedFiles.length === 0 ? (
          <p>No files uploaded yet.</p>
        ) : (
          <div className="file-list">
            {uploadedFiles.map((file) => (
              <div key={file.id} className="file-item">
                <div className="file-info">
                  <File size={16} />
                  <div>
                    <div className="file-name">{file.name}</div>
                    <div className="file-details">
                      {format_file_size(file.size)} • {file.uploadTime.toLocaleString()}
                    </div>
                    <div className="file-id">ID: {file.id}</div>
                  </div>
                </div>
                <div className="file-actions">
                  <button
                    className="button secondary"
                    onClick={() => handleDownload(file.id)}
                    disabled={isDownloading}
                  >
                    <Download size={14} />
                  </button>
                  <button
                    className="button danger"
                    onClick={() => removeUploadedFile(file.id)}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
      
      <div>
        <h4>Cache Management</h4>
        <div className="stats-grid">
          <div className="stat-card">
            <div className="stat-value">{format_file_size(cacheSize)}</div>
            <div className="stat-label">Cache Size</div>
          </div>
          <div className="stat-card">
            <div className="stat-value">{uploadedFiles.length}</div>
            <div className="stat-label">Files Tracked</div>
          </div>
        </div>
        
        <div className="form-group">
          <button
            className="button secondary"
            onClick={handleClearCache}
          >
            <Trash2 size={16} />
            Clear Cache
          </button>
          <button
            className="button secondary"
            onClick={updateCacheSize}
          >
            Refresh Size
          </button>
        </div>
      </div>
      
      <div className="info-section">
        <h4>File Management Features</h4>
        <ul>
          <li><strong>Large File Support:</strong> Automatic chunking for files of any size</li>
          <li><strong>Progress Tracking:</strong> Real-time upload and download progress</li>
          <li><strong>Resumable Transfers:</strong> Resume interrupted uploads</li>
          <li><strong>Caching:</strong> Intelligent file caching for better performance</li>
          <li><strong>Drag & Drop:</strong> Easy file selection with drag and drop</li>
        </ul>
      </div>
    </div>
  )
}

export default FileSection