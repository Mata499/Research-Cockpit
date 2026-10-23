$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)
if (-not (Test-Path "node_modules")) { npm install }
npm run validate
npm run tauri:dev
