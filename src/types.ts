export type ProjectStatus = "active" | "paused" | "completed" | "cancelled";
export type TaskStatus = "not_started" | "in_progress" | "waiting" | "blocked" | "completed" | "cancelled";
export type Importance = "low" | "normal" | "high" | "critical";

export interface BootstrapState {
  configured: boolean;
  dataRoot: string;
  databasePath: string;
  appVersion: string;
}

export interface CursorPage<T> {
  items: T[];
  total: number;
  offset: number;
  limit: number;
}

export interface ProjectSummary {
  id: string;
  name: string;
  status: ProjectStatus;
  currentStage: string | null;
  progress: number;
  plannedEndDate: string | null;
  nearestDeadline: string | null;
  blockedCount: number;
  priority: number;
  pinned: boolean;
  description: string;
  updatedAt: string;
}

export interface ProjectStage {
  id: string;
  projectId: string;
  name: string;
  weight: number;
  position: number;
  progress: number;
  taskCount: number;
}

export interface ProjectDetail extends ProjectSummary {
  goal: string;
  startDate: string | null;
  createdAt: string;
  achievementId: string | null;
  stages: ProjectStage[];
  counts: {
    tasks: number;
    experiments: number;
    literature: number;
    files: number;
  };
}

export interface TaskItem {
  id: string;
  projectId: string;
  parentId: string | null;
  stageId: string | null;
  stageName: string | null;
  title: string;
  description: string;
  status: TaskStatus;
  importance: Importance;
  dueAt: string | null;
  estimatedMinutes: number | null;
  weight: number;
  progress: number;
  dependencyBlocked: boolean;
  createdAt: string;
  updatedAt: string;
}


export interface ProjectStageSaveItem {
  id: string | null;
  key: string;
  name: string;
  weight: number;
}

export interface ProjectStageMigrationInput {
  fromStageId: string;
  toStageKey: string;
}

export interface ProjectStagesSaveInput {
  projectId: string;
  stages: ProjectStageSaveItem[];
  migrations: ProjectStageMigrationInput[];
}

export interface TaskUpdateInput {
  id: string;
  stageId: string;
  title: string;
  description: string;
  importance: Importance;
  weight: number;
}

export interface ExperimentItem {
  id: string;
  projectId: string;
  title: string;
  status: string;
  experimentDate: string | null;
  summary: string;
  contentJson: string;
  contentText: string;
  createdAt: string;
  updatedAt: string;
}

export interface PaperChapter {
  id: string;
  projectId: string;
  title: string;
  status: string;
  outline: string;
  body: string;
  position: number;
  updatedAt: string;
}

export interface LongTaskProgress {
  taskId: string;
  taskKind: string;
  status: "running" | "completed" | "cancelled" | "failed";
  current: number;
  total: number;
  message: string;
}

export interface ManagedFile {
  id: string;
  projectId: string;
  category: string;
  folderId: string | null;
  displayName: string;
  relativePath: string;
  extension: string;
  sizeBytes: number;
  versionCount: number;
  currentHash: string;
  modifiedAt: string;
  createdAt: string;
}

export interface ManagedFileListItem {
  id: string;
  category: string;
  folderId: string | null;
  displayName: string;
  extension: string;
  sizeBytes: number;
  versionCount: number;
  modifiedAt: string;
}

export interface ManagedFilePage {
  items: ManagedFileListItem[];
  total: number;
  offset: number;
  limit: number;
  hasMore: boolean;
}

export interface ProjectFileCategory {
  projectId: string;
  categoryKey: string;
  displayName: string;
  isSystem: boolean;
  fileCount: number;
  folderCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface ProjectFileFolder {
  id: string;
  projectId: string;
  category: string;
  name: string;
  parentId: string | null;
  position: number;
  directFileCount: number;
  totalFileCount: number;
  childCount: number;
  createdAt: string;
  updatedAt: string;
}

export type CompetitionFileRole = "code" | "certificate";

export interface CompetitionProject {
  id: string;
  name: string;
  codeFileCount: number;
  certificateFileCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface CompetitionProjectCreateInput {
  name: string;
}

export interface CompetitionProjectUpdateInput {
  id: string;
  name: string;
}

export interface CompetitionFileFolder {
  id: string;
  competitionId: string;
  parentId: string | null;
  name: string;
  directFileCount: number;
  childCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface CompetitionFileItem {
  id: string;
  competitionId: string;
  folderId: string | null;
  fileRole: CompetitionFileRole;
  displayName: string;
  extension: string;
  sizeBytes: number;
  versionCount: number;
  modifiedAt: string;
  createdAt: string;
}

export interface CompetitionFilesImportResult {
  imported: CompetitionFileItem[];
  importedFolderCount: number;
  failures: FileImportFailure[];
}

export interface PersonalFileFolder {
  id: string;
  parentId: string | null;
  name: string;
  directFileCount: number;
  childCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface PersonalFileItem {
  id: string;
  folderId: string | null;
  displayName: string;
  extension: string;
  sizeBytes: number;
  versionCount: number;
  modifiedAt: string;
  createdAt: string;
}

export interface FileImportFailure {
  path: string;
  error: string;
}

export interface PersonalFilesImportResult {
  imported: PersonalFileItem[];
  importedFolderCount: number;
  failures: FileImportFailure[];
}

export interface FileVersion {
  id: string;
  fileId: string;
  versionNo: number;
  hash: string;
  sizeBytes: number;
  createdAt: string;
}

export interface LiteratureAuthor {
  name: string;
  email: string;
  affiliation: string;
  isCorresponding: boolean;
  marker: string;
  confidence: number;
  source: string;
}

export interface LiteratureItem {
  id: string;
  title: string;
  firstAuthor: string;
  authors: string[];
  authorDetails: LiteratureAuthor[];
  year: number | null;
  journal: string;
  doi: string;
  abstractText: string;
  keywords: string[];
  documentType: "article" | "thesis" | "conference" | "preprint" | "other";
  recognitionConfidence: number;
  recognitionWarnings: string[];
  recognitionMetadata: string;
  readingStatus: "unread" | "reading" | "read";
  tags: string[];
  projectCount: number;
  filePath: string | null;
  note: string;
  importedAt: string;
  updatedAt: string;
  folderId: string | null;
  folderName: string | null;
  lastReadPage: number;
  totalPages: number;
  readingProgress: number;
}

export interface ProjectLiteratureFile {
  id: string;
  title: string;
  firstAuthor: string;
  year: number | null;
  journal: string;
  fileAvailable: boolean;
  updatedAt: string;
  folderId: string | null;
  folderName: string | null;
}

export interface LiteratureFolder {
  id: string;
  name: string;
  parentId: string | null;
  position: number;
  directCount: number;
  totalCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface LiteratureFolderOverview {
  folders: LiteratureFolder[];
  totalCount: number;
  uncategorizedCount: number;
}

export interface DetectedTextField {
  value: string;
  confidence: number;
  source: string;
  warning: string | null;
  evidence?: string;
}

export interface DetectedListField {
  value: string[];
  confidence: number;
  source: string;
  warning: string | null;
  evidence?: string;
}

export interface DetectedAuthorField {
  value: LiteratureAuthor[];
  confidence: number;
  source: string;
  warning: string | null;
  evidence?: string;
}

export interface DetectedYearField {
  value: number | null;
  confidence: number;
  source: string;
  warning: string | null;
  evidence?: string;
}

export interface PdfToolStatus {
  pdftotextAvailable: boolean;
  pdftoppmAvailable: boolean;
  tesseractAvailable: boolean;
  chineseOcrAvailable: boolean;
  ocrReady: boolean;
}

export interface LiteratureOnlineVerification {
  provider: "crossref";
  mode: "doi" | "bibliographic";
  status: "matched" | "no-match" | "conflict" | "unavailable" | "skipped";
  matchScore: number;
  checkedAt: string;
  canonicalDoi: string;
  canonicalTitle: string;
  notes: string[];
}

export interface LiteratureDetection {
  sourcePath: string;
  fileName: string;
  pageCount: number;
  scanLikely: boolean;
  overallConfidence: number;
  title: DetectedTextField;
  authors: DetectedListField;
  authorDetails: DetectedAuthorField;
  year: DetectedYearField;
  journal: DetectedTextField;
  doi: DetectedTextField;
  abstractText: DetectedTextField;
  keywords: DetectedListField;
  documentType: DetectedTextField;
  warnings: string[];
  toolStatus: PdfToolStatus;
  onlineVerification?: LiteratureOnlineVerification;
}

export interface LiteratureAnalysisResult {
  sourcePath: string;
  fileName: string;
  detection: LiteratureDetection | null;
  error: string | null;
}

export interface KnowledgeCard {
  id: string;
  title: string;
  summary: string;
  content: string;
  sourceLiteratureId: string | null;
  sourceTitle: string | null;
  tags: string[];
  projectCount: number;
  projectIds: string[];
  updatedAt: string;
}


export interface QuickCaptureItem {
  id: string;
  content: string;
  category: string;
  processed: boolean;
  processedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CalendarEvent {
  source?: "qq";
  allDay?: boolean;
  accountId?: string;
  calendarUrl?: string;
  editable?: boolean;
  id: string;
  title: string;
  eventType: string;
  startAt: string;
  endAt: string | null;
  location: string;
  notes: string;
  reminderMinutes: number | null;
}

export interface TodoItem {
  id: string;
  title: string;
  pinned: boolean;
  completed: boolean;
  completedAt: string | null;
  createdAt: string;
  updatedAt: string;
  source: "local" | "qq";
  dueAt: string | null;
  pendingSync: boolean;
}

export interface DailyReview {
  id: string;
  reviewDate: string;
  content: string;
  completedAt: string | null;
  updatedAt: string;
}

export interface Achievement {
  id: string;
  projectId: string | null;
  projectName: string | null;
  title: string;
  summary: string;
  completedAt: string;
  details: string;
}


export interface CountdownItem {
  id: string;
  title: string;
  targetDate: string;
}

export interface DashboardData {
  greeting: string;
  quote: { text: string; author: string; source: string };
  countdowns: CountdownItem[];
  focusTasks: TaskItem[];
  todos: TodoItem[];
  events: CalendarEvent[];
  projects: ProjectSummary[];
  review: DailyReview | null;
}

export interface TrashItem {
  id: string;
  entityType: string;
  entityId: string;
  title: string;
  originalLocation: string;
  deletedAt: string;
  purgeAt: string;
  daysRemaining: number;
}

export interface NotificationItem {
  id: string;
  title: string;
  body: string;
  category: string;
  read: boolean;
  entityType: string | null;
  entityId: string | null;
  actionPath: string | null;
  createdAt: string;
}

export type SearchEntityType =
  | "project"
  | "task"
  | "experiment"
  | "project_file"
  | "literature"
  | "pdf_text"
  | "pdf_annotation"
  | "knowledge_card"
  | "personal_file"
  | "competition"
  | "competition_file"
  | "mail_message"
  | "quick_capture";

export interface SearchResult {
  entityType: SearchEntityType;
  entityId: string;
  title: string;
  subtitle: string;
  snippet: string;
  actionPath: string;
  score: number;
}

export interface AppSettings {
  theme: "light" | "dark";
  fontSize: "small" | "medium" | "large";
  reviewReminderEnabled: boolean;
  reviewReminderTime: string;
  backupMode: "manual" | "daily" | "weekly";
  backupLocation: string;
  fileWatchEnabled: boolean;
  fileWatchIntervalMinutes: number;
  releaseChannel: "stable" | "preview";
  aiApiKeyConfigured: boolean;
}


export interface DailyFocusPlan {
  focusDate: string;
  confirmed: boolean;
  tasks: TaskItem[];
  candidates: TaskItem[];
}

export interface DueReminder {
  notificationId: string;
  title: string;
  body: string;
  category: string;
  actionPath: string | null;
}

export interface ProjectChoice {
  id: string;
  name: string;
  status: ProjectStatus;
}

export interface ExportResult {
  id: string;
  exportKind: string;
  filePath: string;
  fallbackPath: string | null;
  warning: string | null;
}

export interface ExportRecord {
  id: string;
  exportKind: string;
  projectId: string | null;
  label: string;
  filePath: string;
  status: "running" | "completed" | "completed_with_warning" | "failed";
  warningMessage: string;
  errorMessage: string;
  createdAt: string;
  completedAt: string | null;
}

export interface HealthCheckItem {
  group: "database" | "filesystem" | "pdf" | "mail" | "system";
  key: string;
  label: string;
  status: "ok" | "warning" | "error";
  detail: string;
}

export interface HealthStorageItem {
  key: string;
  label: string;
  bytes: number;
  fileCount: number;
  detail: string;
}

export interface SystemHealthReport {
  generatedAt: string;
  overallStatus: "ok" | "warning" | "error";
  dataRoot: string;
  databasePath: string;
  checks: HealthCheckItem[];
  storage: HealthStorageItem[];
}

export interface HealthCleanupResult {
  target: string;
  label: string;
  removedFiles: number;
  removedRecords: number;
  freedBytes: number;
  completedAt: string;
  detail: string;
}

export interface BackupVerificationCheck {
  key: string;
  label: string;
  status: "ok" | "warning" | "error";
  detail: string;
}

export interface BackupVerificationReport {
  archivePath: string;
  verifiedAt: string;
  overallStatus: "ok" | "warning" | "error";
  formatVersion: number;
  createdAt: string;
  label: string;
  backupKind: string;
  archiveSizeBytes: number;
  archiveEntryCount: number;
  dataFileCount: number;
  dataBytes: number;
  checksumVerifiedCount: number;
  checks: BackupVerificationCheck[];
}

export type MailProvider = "custom" | "gmail" | "outlook" | "qq" | "163";
export type MailAuthType = "password" | "oauth2";
export type MailSecurity = "tls" | "starttls";
export type MailConnectionStatus = "untested" | "ok" | "error";

export interface MailAccountSummary {
  totalAccounts: number;
  enabledAccounts: number;
  connectedAccounts: number;
  storedMessages: number;
  unreadMessages: number;
  unreadThreads: number;
  inboxUnreadThreads: number;
}

export interface MailAccount {
  id: string;
  displayName: string;
  email: string;
  provider: MailProvider;
  authType: MailAuthType;
  imapHost: string;
  imapPort: number;
  security: MailSecurity;
  username: string;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: MailSecurity;
  smtpUsername: string;
  enabled: boolean;
  hasSecret: boolean;
  lastTestedAt: string | null;
  lastTestStatus: MailConnectionStatus;
  lastError: string;
  lastSyncedAt: string | null;
  syncStatus: "idle" | "syncing" | "ok" | "error";
  syncProgress: number;
  lastSyncError: string;
  oauthClientId: string;
  oauthTenant: string;
  createdAt: string;
  updatedAt: string;
}

export interface MailConnectionTestResult {
  success: boolean;
  greeting: string;
  capabilities: string[];
  elapsedMs: number;
  checkedAt: string;
}

export interface MailFolder {
  id: string;
  accountId: string;
  remoteName: string;
  displayName: string;
  delimiter: string;
  specialUse: string;
  selectable: boolean;
  messageCount: number;
  unreadCount: number;
  lastSyncedAt: string | null;
}

export interface MailMessage {
  id: string;
  accountId: string;
  accountName: string;
  folderId: string;
  folderName: string;
  folderSpecialUse: string;
  remoteUid: number;
  subject: string;
  senderName: string;
  senderEmail: string;
  receivedAt: string | null;
  isRead: boolean;
  isStarred: boolean;
  hasAttachments: boolean;
  preview: string;
}

export interface MailMessageAttachment {
  id: string;
  messageId: string;
  partId: string;
  displayName: string;
  mimeType: string;
  sizeBytes: number;
  relativePath: string | null;
  downloaded: boolean;
  personalFileId: string | null;
}

export interface MailAttachmentPersonalFileSaveResult {
  attachmentId: string;
  personalFileId: string;
  alreadySaved: boolean;
}

export interface MailMessageDetail {
  message: MailMessage;
  recipients: string[];
  cc: string[];
  sentAt: string | null;
  textBody: string;
  htmlBody: string;
  attachments: MailMessageAttachment[];
}

export interface MailSyncResult {
  accountId: string;
  foldersSeen: number;
  messagesAdded: number;
  messagesUpdated: number;
  warning: string;
  completedAt: string;
}

export interface MailThreadSummary {
  id: string;
  accountId: string;
  accountName: string;
  folderName: string;
  threadKey: string;
  subject: string;
  senderName: string;
  senderEmail: string;
  receivedAt: string | null;
  isRead: boolean;
  isStarred: boolean;
  hasAttachments: boolean;
  preview: string;
  messageCount: number;
  unreadCount: number;
  attachmentCount: number;
}

export interface MailThreadDetail {
  threadKey: string;
  messageCount: number;
  unreadCount: number;
  attachmentCount: number;
  messages: MailMessageDetail[];
}

export interface MailOAuthAuthorizeResult {
  accountId: string;
  expiresAt: number;
  hasRefreshToken: boolean;
}


export interface MailComposeAttachment {
  id: string;
  draftId: string;
  displayName: string;
  mimeType: string;
  sizeBytes: number;
  relativePath: string;
}

export interface MailComposeDraft {
  id: string;
  accountId: string;
  accountName: string;
  accountEmail: string;
  mode: "new" | "reply" | "reply_all" | "forward";
  sourceMessageId: string | null;
  threadKey: string;
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  bodyText: string;
  bodyHtml: string;
  sendState: "draft" | "sending" | "failed" | "sent";
  lastError: string;
  attachmentCount: number;
  createdAt: string;
  updatedAt: string;
  attachments: MailComposeAttachment[];
}

export interface MailComposeSignature {
  accountId: string;
  bodyText: string;
  bodyHtml: string;
  includeNew: boolean;
  includeReply: boolean;
  includeForward: boolean;
}

export interface MailContactSuggestion {
  name: string;
  email: string;
  frequency: number;
  lastSeenAt: string;
}

export interface MailSendResult {
  draftId: string;
  accountId: string;
  messageId: string;
  sentFolderAppended: boolean;
  sentAt: string;
  warning: string;
}

export interface MailRuntimeSettings {
  backgroundSyncEnabled: boolean;
  syncIntervalMinutes: number;
  notifyNewMessages: boolean;
  notifyInboxOnly: boolean;
  notifyUnreadOnly: boolean;
  notificationQuietHoursEnabled: boolean;
  notificationQuietHoursStart: string;
  notificationQuietHoursEnd: string;
  notificationDisabledAccountIds: string[];
  allowRemoteImages: boolean;
  initialSyncLimit: number;
  historySyncLimit: number;
}

export interface PdfReaderDocument {
  literatureId: string;
  title: string;
  absolutePath: string;
  fileName: string;
  totalPages: number;
  hasTextLayer: boolean;
  indexedPages: number;
  indexComplete: boolean;
  indexSource: "none" | "text" | "poppler" | "ocr";
  ocrReady: boolean;
  cacheHit: boolean;
}

export interface PdfAutoOcrProgress {
  taskId: string;
  status: "running" | "completed" | "partial" | "cancelled";
  processedPages: number;
  totalPages: number;
  pageNumber: number;
  pageSource: "pending" | "text" | "poppler" | "ocr" | "failed";
  textPages: number;
  ocrPages: number;
  failedPages: number;
  message: string;
}

export interface PdfAutoOcrSummary {
  totalPages: number;
  processedPages: number;
  textPages: number;
  ocrPages: number;
  failedPages: number;
  complete: boolean;
}

export interface PdfReadingState {
  literatureId: string;
  currentPage: number;
  totalPages: number;
  zoom: number;
  viewMode: "continuous" | "single";
  fitMode: "width" | "page" | "custom";
  rotation: 0 | 90 | 180 | 270;
  scrollOffset: number;
  readStatus: "unread" | "reading" | "read";
  lastOpenedAt: string | null;
}

export interface PdfBookmark {
  id: string;
  literatureId: string;
  pageNumber: number;
  label: string;
  createdAt: string;
}

export interface PdfPageText {
  literatureId: string;
  pageNumber: number;
  content: string;
  source: "none" | "text" | "ocr";
}

export interface PdfOcrWord {
  text: string;
  confidence: number;
  left: number;
  top: number;
  width: number;
  height: number;
  blockNumber: number;
  paragraphNumber: number;
  lineNumber: number;
  wordNumber: number;
}

export interface PdfOcrPage {
  literatureId: string;
  pageNumber: number;
  imageWidth: number;
  imageHeight: number;
  words: PdfOcrWord[];
  cached: boolean;
}

export interface PdfOcrPageLayer {
  literatureId: string;
  pageNumber: number;
  words: PdfOcrWord[];
}

export interface PdfAnnotation {
  id: string;
  literatureId: string;
  pageNumber: number;
  annotationType: "note" | "quote" | "highlight";
  selectedText: string;
  content: string;
  color: string;
  positionJson: string;
  bookmarked: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface PdfSearchHit {
  pageNumber: number;
  snippet: string;
}

export interface PdfSearchProgress {
  taskId: string;
  status: "running" | "completed" | "cancelled" | "failed";
  currentPage: number;
  totalPages: number;
  message: string;
  hits: PdfSearchHit[];
}
