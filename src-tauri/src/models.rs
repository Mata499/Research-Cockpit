use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapState {
    pub configured: bool,
    pub data_root: String,
    pub database_path: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub status: String,
    pub current_stage: Option<String>,
    pub progress: f64,
    pub planned_end_date: Option<String>,
    pub nearest_deadline: Option<String>,
    pub blocked_count: i64,
    pub priority: i64,
    pub pinned: bool,
    pub description: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStage {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub weight: f64,
    pub position: i64,
    pub progress: f64,
    pub task_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCounts {
    pub tasks: i64,
    pub experiments: i64,
    pub literature: i64,
    pub files: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDetail {
    #[serde(flatten)]
    pub summary: ProjectSummary,
    pub goal: String,
    pub start_date: Option<String>,
    pub created_at: String,
    pub achievement_id: Option<String>,
    pub stages: Vec<ProjectStage>,
    pub counts: ProjectCounts,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListArgs {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
    pub query: Option<String>,
    pub status: Option<String>,
    pub blocked_only: Option<bool>,
    pub stage: Option<String>,
    pub priority: Option<i64>,
    pub end_before: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageInput {
    pub name: String,
    pub weight: f64,
    pub position: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateInput {
    pub name: String,
    pub description: String,
    pub priority: i64,
    pub planned_end_date: Option<String>,
    pub stages: Vec<StageInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdateInput {
    pub id: String,
    pub name: String,
    pub description: String,
    pub priority: i64,
    pub planned_end_date: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStatusInput {
    pub id: String,
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCompleteInput {
    pub id: String,
    pub create_achievement: bool,
    pub achievement_title: String,
    pub summary: String,
    pub details: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskItem {
    pub id: String,
    pub project_id: String,
    pub parent_id: Option<String>,
    pub stage_id: Option<String>,
    pub stage_name: Option<String>,
    pub title: String,
    pub description: String,
    pub status: String,
    pub importance: String,
    pub due_at: Option<String>,
    pub estimated_minutes: Option<i64>,
    pub weight: f64,
    pub progress: f64,
    pub dependency_blocked: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskListArgs {
    pub project_id: String,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
    pub status: Option<String>,
    pub stage_id: Option<String>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreateInput {
    pub project_id: String,
    pub stage_id: String,
    pub title: String,
    pub description: String,
    pub importance: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskUpdateInput {
    pub id: String,
    pub stage_id: String,
    pub title: String,
    pub description: String,
    pub importance: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStageSaveItem {
    pub id: Option<String>,
    pub key: String,
    pub name: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStageMigrationInput {
    pub from_stage_id: String,
    pub to_stage_key: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStagesSaveInput {
    pub project_id: String,
    pub stages: Vec<ProjectStageSaveItem>,
    pub migrations: Vec<ProjectStageMigrationInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentItem {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub status: String,
    pub experiment_date: Option<String>,
    pub summary: String,
    pub content_json: String,
    #[serde(rename = "contentText", alias = "contentMarkdown")]
    pub content_text: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentCreateInput {
    pub project_id: String,
    pub title: String,
    #[serde(rename = "contentText", alias = "contentMarkdown")]
    pub content_text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentUpdateInput {
    pub id: String,
    pub title: String,
    #[serde(rename = "contentText", alias = "contentMarkdown")]
    pub content_text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentFilesAttachInput {
    pub experiment_id: String,
    pub file_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFile {
    pub id: String,
    pub project_id: String,
    pub category: String,
    pub folder_id: Option<String>,
    pub display_name: String,
    pub relative_path: String,
    pub extension: String,
    pub size_bytes: i64,
    pub version_count: i64,
    pub current_hash: String,
    pub modified_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFileListItem {
    pub id: String,
    pub category: String,
    pub folder_id: Option<String>,
    pub display_name: String,
    pub extension: String,
    pub size_bytes: i64,
    pub version_count: i64,
    pub modified_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFilePage {
    pub items: Vec<ManagedFileListItem>,
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileVersion {
    pub id: String,
    pub file_id: String,
    pub version_no: i64,
    pub hash: String,
    pub size_bytes: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFilesImportInput {
    pub project_id: String,
    pub category: String,
    #[serde(default)]
    pub folder_id: Option<String>,
    pub paths: Vec<String>,
    pub conflict_mode: String,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LongTaskProgress {
    pub task_id: String,
    pub task_kind: String,
    pub status: String,
    pub current: usize,
    pub total: usize,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFileRenameInput {
    pub id: String,
    pub new_base_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFileMoveInput {
    pub id: String,
    pub target_category: String,
    #[serde(default)]
    pub target_folder_id: Option<String>,
    pub keep_both: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileCategory {
    pub project_id: String,
    pub category_key: String,
    pub display_name: String,
    pub is_system: bool,
    pub file_count: i64,
    pub folder_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileCategoryCreateInput {
    pub project_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileCategoryRenameInput {
    pub project_id: String,
    pub category_key: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileFolder {
    pub id: String,
    pub project_id: String,
    pub category: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub position: i64,
    pub direct_file_count: i64,
    pub total_file_count: i64,
    pub child_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionProject {
    pub id: String,
    pub name: String,
    pub code_file_count: i64,
    pub certificate_file_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionProjectCreateInput {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionProjectUpdateInput {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionFileFolder {
    pub id: String,
    pub competition_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub direct_file_count: i64,
    pub child_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionFileItem {
    pub id: String,
    pub competition_id: String,
    pub folder_id: Option<String>,
    pub file_role: String,
    pub display_name: String,
    pub extension: String,
    pub size_bytes: i64,
    pub version_count: i64,
    pub modified_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionFolderCreateInput {
    pub competition_id: String,
    pub parent_id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionFilesImportInput {
    pub competition_id: String,
    pub file_role: String,
    pub folder_id: Option<String>,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionFilesImportResult {
    pub imported: Vec<CompetitionFileItem>,
    pub imported_folder_count: usize,
    pub failures: Vec<FileImportFailure>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRenameInput {
    pub id: String,
    pub new_base_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMoveInput {
    pub id: String,
    pub target_folder_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRenameInput {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMoveInput {
    pub id: String,
    pub target_parent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalFileFolder {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub direct_file_count: i64,
    pub child_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalFileItem {
    pub id: String,
    pub folder_id: Option<String>,
    pub display_name: String,
    pub extension: String,
    pub size_bytes: i64,
    pub version_count: i64,
    pub modified_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalFolderCreateInput {
    pub parent_id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalFilesImportInput {
    pub folder_id: Option<String>,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileImportFailure {
    pub path: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalFilesImportResult {
    pub imported: Vec<PersonalFileItem>,
    pub imported_folder_count: usize,
    pub failures: Vec<FileImportFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureAuthor {
    pub name: String,
    pub email: String,
    pub affiliation: String,
    pub is_corresponding: bool,
    pub marker: String,
    pub confidence: f64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureItem {
    pub id: String,
    pub title: String,
    pub first_author: String,
    pub authors: Vec<String>,
    pub author_details: Vec<LiteratureAuthor>,
    pub year: Option<i64>,
    pub journal: String,
    pub doi: String,
    pub abstract_text: String,
    pub keywords: Vec<String>,
    pub document_type: String,
    pub recognition_confidence: f64,
    pub recognition_warnings: Vec<String>,
    pub recognition_metadata: String,
    pub reading_status: String,
    pub tags: Vec<String>,
    pub project_count: i64,
    pub file_path: Option<String>,
    pub note: String,
    pub imported_at: String,
    pub updated_at: String,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
    pub last_read_page: i64,
    pub total_pages: i64,
    pub reading_progress: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLiteratureFile {
    pub id: String,
    pub title: String,
    pub first_author: String,
    pub year: Option<i64>,
    pub journal: String,
    pub file_available: bool,
    pub updated_at: String,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureFolder {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub position: i64,
    pub direct_count: i64,
    pub total_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureFolderOverview {
    pub folders: Vec<LiteratureFolder>,
    pub total_count: i64,
    pub uncategorized_count: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureFolderCreateInput {
    pub name: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureFolderUpdateInput {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureFolderDeleteInput {
    pub id: String,
    pub strategy: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureMoveInput {
    pub id: String,
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureListArgs {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
    pub query: Option<String>,
    pub reading_status: Option<String>,
    pub year: Option<i64>,
    pub tag: Option<String>,
    pub project_id: Option<String>,
    pub sort: Option<String>,
    pub folder_mode: Option<String>,
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedTextField {
    pub value: String,
    pub confidence: f64,
    pub source: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedListField {
    pub value: Vec<String>,
    pub confidence: f64,
    pub source: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedAuthorField {
    pub value: Vec<LiteratureAuthor>,
    pub confidence: f64,
    pub source: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedYearField {
    pub value: Option<i64>,
    pub confidence: f64,
    pub source: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfToolStatus {
    pub pdftotext_available: bool,
    pub pdftoppm_available: bool,
    pub tesseract_available: bool,
    pub chinese_ocr_available: bool,
    pub ocr_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureDetection {
    pub source_path: String,
    pub file_name: String,
    pub page_count: i64,
    pub scan_likely: bool,
    pub overall_confidence: f64,
    pub title: DetectedTextField,
    pub authors: DetectedListField,
    pub author_details: DetectedAuthorField,
    pub year: DetectedYearField,
    pub journal: DetectedTextField,
    pub doi: DetectedTextField,
    pub abstract_text: DetectedTextField,
    pub keywords: DetectedListField,
    pub document_type: DetectedTextField,
    pub warnings: Vec<String>,
    pub tool_status: PdfToolStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureAnalysisResult {
    pub source_path: String,
    pub file_name: String,
    pub detection: Option<LiteratureDetection>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureCreateInput {
    pub source_path: String,
    pub title: String,
    pub authors: Vec<String>,
    pub author_details: Vec<LiteratureAuthor>,
    pub year: Option<i64>,
    pub journal: String,
    pub doi: String,
    pub abstract_text: String,
    pub keywords: Vec<String>,
    pub document_type: String,
    pub note: String,
    pub recognition_confidence: f64,
    pub recognition_warnings: Vec<String>,
    pub recognition_metadata: String,
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureUpdateInput {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub author_details: Vec<LiteratureAuthor>,
    pub year: Option<i64>,
    pub journal: String,
    pub doi: String,
    pub abstract_text: String,
    pub keywords: Vec<String>,
    pub document_type: String,
    pub note: String,
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureContentUpdateInput {
    pub id: String,
    pub field: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeCard {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub content: String,
    pub source_literature_id: Option<String>,
    pub source_title: Option<String>,
    pub tags: Vec<String>,
    pub project_count: i64,
    pub project_ids: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeCardListArgs {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
    pub query: Option<String>,
    pub tag: Option<String>,
    pub project_id: Option<String>,
    pub source_literature_id: Option<String>,
    pub card_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeCardCreateInput {
    pub title: String,
    pub summary: String,
    pub content: String,
    pub source_literature_id: Option<String>,
    pub tags: Vec<String>,
    pub project_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub event_type: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub reminder_minutes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub source: Option<String>,
    #[serde(default)]
    pub all_day: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEventCreateInput {
    pub title: String,
    pub event_type: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub reminder_minutes: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEventUpdateInput {
    pub id: String,
    pub title: String,
    pub event_type: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub location: String,
    pub notes: String,
    pub reminder_minutes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    pub pinned: bool,
    pub completed: bool,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub source: String,
    pub due_at: Option<String>,
    pub pending_sync: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoListArgs {
    pub completed: Option<bool>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoCreateInput {
    pub title: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyReview {
    pub id: String,
    pub review_date: String,
    pub content: String,
    pub completed_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyReviewInput {
    pub review_date: String,
    pub content: String,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewIndexItem {
    pub review_date: String,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Achievement {
    pub id: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub title: String,
    pub summary: String,
    pub details: String,
    pub completed_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementUpdateInput {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub details: String,
    pub completed_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CountdownItem {
    pub id: String,
    pub title: String,
    pub target_date: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteItem {
    pub text: String,
    pub author: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardData {
    pub greeting: String,
    pub quote: QuoteItem,
    pub countdowns: Vec<CountdownItem>,
    pub focus_tasks: Vec<TaskItem>,
    pub todos: Vec<TodoItem>,
    pub events: Vec<CalendarEvent>,
    pub projects: Vec<ProjectSummary>,
    pub review: Option<DailyReview>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectOverview {
    pub tasks: Vec<TaskItem>,
    pub experiments: Vec<ExperimentItem>,
    pub files: Vec<ManagedFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    pub id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub title: String,
    pub original_location: String,
    pub deleted_at: String,
    pub purge_at: String,
    pub days_remaining: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationItem {
    pub id: String,
    pub title: String,
    pub body: String,
    pub category: String,
    pub read: bool,
    pub entity_type: Option<String>,
    pub entity_id: Option<String>,
    pub action_path: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub entity_type: String,
    pub entity_id: String,
    pub title: String,
    pub subtitle: String,
    pub snippet: String,
    pub action_path: String,
    pub score: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureInput {
    pub content: String,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureItem {
    pub id: String,
    pub content: String,
    pub category: String,
    pub processed: bool,
    pub processed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureListArgs {
    pub query: Option<String>,
    pub category: Option<String>,
    pub processed: Option<bool>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureUpdateInput {
    pub id: String,
    pub content: String,
    pub category: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureTaskConversionInput {
    pub id: String,
    pub project_id: String,
    pub stage_id: String,
    pub importance: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureExperimentConversionInput {
    pub id: String,
    pub project_id: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCaptureKnowledgeCardConversionInput {
    pub id: String,
    pub title: Option<String>,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub theme: String,
    pub font_size: String,
    pub review_reminder_enabled: bool,
    pub review_reminder_time: String,
    pub backup_mode: String,
    pub backup_location: String,
    pub file_watch_enabled: bool,
    pub file_watch_interval_minutes: i64,
    pub release_channel: String,
    pub ai_api_key_configured: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyFocusPlan {
    pub focus_date: String,
    pub confirmed: bool,
    pub tasks: Vec<TaskItem>,
    pub candidates: Vec<TaskItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyFocusSaveInput {
    pub focus_date: String,
    pub task_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DueReminder {
    pub notification_id: String,
    pub title: String,
    pub body: String,
    pub category: String,
    pub action_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CountdownCreateInput {
    pub title: String,
    pub target_date: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CountdownUpdateInput {
    pub id: String,
    pub title: String,
    pub target_date: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureProjectsSetInput {
    pub literature_id: String,
    pub project_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeCardUpdateInput {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub content: String,
    pub tags: Vec<String>,
    pub project_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectChoice {
    pub id: String,
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectReportExportInput {
    pub project_id: String,
    pub template: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataExportInput {
    pub export_kind: String,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub id: String,
    pub export_kind: String,
    pub file_path: String,
    pub fallback_path: Option<String>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRecord {
    pub id: String,
    pub export_kind: String,
    pub project_id: Option<String>,
    pub label: String,
    pub file_path: String,
    pub status: String,
    pub warning_message: String,
    pub error_message: String,
    pub created_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthCheckItem {
    pub group: String,
    pub key: String,
    pub label: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthStorageItem {
    pub key: String,
    pub label: String,
    pub bytes: u64,
    pub file_count: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemHealthReport {
    pub generated_at: String,
    pub overall_status: String,
    pub data_root: String,
    pub database_path: String,
    pub checks: Vec<HealthCheckItem>,
    pub storage: Vec<HealthStorageItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthCleanupResult {
    pub target: String,
    pub label: String,
    pub removed_files: u64,
    pub removed_records: u64,
    pub freed_bytes: u64,
    pub completed_at: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupVerificationCheck {
    pub key: String,
    pub label: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupVerificationReport {
    pub archive_path: String,
    pub verified_at: String,
    pub overall_status: String,
    pub format_version: i64,
    pub created_at: String,
    pub label: String,
    pub backup_kind: String,
    pub archive_size_bytes: i64,
    pub archive_entry_count: i64,
    pub data_file_count: i64,
    pub data_bytes: i64,
    pub checksum_verified_count: i64,
    pub checks: Vec<BackupVerificationCheck>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccountSummary {
    pub total_accounts: i64,
    pub enabled_accounts: i64,
    pub connected_accounts: i64,
    pub stored_messages: i64,
    pub unread_messages: i64,
    pub unread_threads: i64,
    pub inbox_unread_threads: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccount {
    pub id: String,
    pub display_name: String,
    pub email: String,
    pub provider: String,
    pub auth_type: String,
    pub imap_host: String,
    pub imap_port: i64,
    pub security: String,
    pub username: String,
    pub smtp_host: String,
    pub smtp_port: i64,
    pub smtp_security: String,
    pub smtp_username: String,
    pub enabled: bool,
    pub has_secret: bool,
    pub last_tested_at: Option<String>,
    pub last_test_status: String,
    pub last_error: String,
    pub last_synced_at: Option<String>,
    pub sync_status: String,
    pub sync_progress: i64,
    pub last_sync_error: String,
    pub oauth_client_id: String,
    pub oauth_tenant: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccountConnectionInput {
    pub account_id: Option<String>,
    pub display_name: String,
    pub email: String,
    pub provider: String,
    pub auth_type: String,
    pub imap_host: String,
    pub imap_port: i64,
    pub security: String,
    pub username: String,
    pub smtp_host: String,
    pub smtp_port: i64,
    pub smtp_security: String,
    pub smtp_username: String,
    pub password: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_tenant: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccountSaveInput {
    pub id: Option<String>,
    pub display_name: String,
    pub email: String,
    pub provider: String,
    pub auth_type: String,
    pub imap_host: String,
    pub imap_port: i64,
    pub security: String,
    pub username: String,
    pub smtp_host: String,
    pub smtp_port: i64,
    pub smtp_security: String,
    pub smtp_username: String,
    pub password: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_client_secret: Option<String>,
    pub oauth_tenant: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccountEnabledInput {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailConnectionTestResult {
    pub success: bool,
    pub greeting: String,
    pub capabilities: Vec<String>,
    pub elapsed_ms: u128,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailFolder {
    pub id: String,
    pub account_id: String,
    pub remote_name: String,
    pub display_name: String,
    pub delimiter: String,
    pub special_use: String,
    pub selectable: bool,
    pub message_count: i64,
    pub unread_count: i64,
    pub last_synced_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessageListArgs {
    pub account_id: Option<String>,
    pub folder_id: Option<String>,
    pub folder_special_use: Option<String>,
    pub query: Option<String>,
    pub unread_only: Option<bool>,
    pub starred_only: Option<bool>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessage {
    pub id: String,
    pub account_id: String,
    pub account_name: String,
    pub folder_id: String,
    pub folder_name: String,
    pub folder_special_use: String,
    pub remote_uid: i64,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub received_at: Option<String>,
    pub is_read: bool,
    pub is_starred: bool,
    pub has_attachments: bool,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessageAttachment {
    pub id: String,
    pub message_id: String,
    pub part_id: String,
    pub display_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub relative_path: Option<String>,
    pub downloaded: bool,
    pub personal_file_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAttachmentPersonalFileSaveResult {
    pub attachment_id: String,
    pub personal_file_id: String,
    pub already_saved: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessageDetail {
    pub message: MailMessage,
    pub recipients: Vec<String>,
    pub cc: Vec<String>,
    pub sent_at: Option<String>,
    pub text_body: String,
    pub html_body: String,
    pub attachments: Vec<MailMessageAttachment>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailThreadSummary {
    pub id: String,
    pub account_id: String,
    pub account_name: String,
    pub folder_name: String,
    pub thread_key: String,
    pub subject: String,
    pub sender_name: String,
    pub sender_email: String,
    pub received_at: Option<String>,
    pub is_read: bool,
    pub is_starred: bool,
    pub has_attachments: bool,
    pub preview: String,
    pub message_count: i64,
    pub unread_count: i64,
    pub attachment_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailThreadDetail {
    pub thread_key: String,
    pub message_count: i64,
    pub unread_count: i64,
    pub attachment_count: i64,
    pub messages: Vec<MailMessageDetail>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailOAuthAuthorizeResult {
    pub account_id: String,
    pub expires_at: i64,
    pub has_refresh_token: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSyncInput {
    pub account_id: String,
    pub history: Option<bool>,
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSyncResult {
    pub account_id: String,
    pub folders_seen: i64,
    pub messages_added: i64,
    pub messages_updated: i64,
    pub warning: String,
    pub completed_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessageFlagInput {
    pub id: String,
    pub value: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessageMoveInput {
    pub id: String,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailComposeAttachment {
    pub id: String,
    pub draft_id: String,
    pub display_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub relative_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailComposeDraft {
    pub id: String,
    pub account_id: String,
    pub account_name: String,
    pub account_email: String,
    pub mode: String,
    pub source_message_id: Option<String>,
    pub thread_key: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub body_html: String,
    pub send_state: String,
    pub last_error: String,
    pub attachment_count: i64,
    pub created_at: String,
    pub updated_at: String,
    pub attachments: Vec<MailComposeAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailComposeSignature {
    pub account_id: String,
    pub body_text: String,
    pub body_html: String,
    pub include_new: bool,
    pub include_reply: bool,
    pub include_forward: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailContactSuggestion {
    pub name: String,
    pub email: String,
    pub frequency: i64,
    pub last_seen_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailComposeCreateInput {
    pub account_id: Option<String>,
    pub mode: String,
    pub source_message_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailComposeSaveInput {
    pub id: String,
    pub account_id: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub body_html: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSendResult {
    pub draft_id: String,
    pub account_id: String,
    pub message_id: String,
    pub sent_folder_appended: bool,
    pub sent_at: String,
    pub warning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailRuntimeSettings {
    pub background_sync_enabled: bool,
    pub sync_interval_minutes: i64,
    pub notify_new_messages: bool,
    pub notify_inbox_only: bool,
    pub notify_unread_only: bool,
    pub notification_quiet_hours_enabled: bool,
    pub notification_quiet_hours_start: String,
    pub notification_quiet_hours_end: String,
    pub notification_disabled_account_ids: Vec<String>,
    pub allow_remote_images: bool,
    pub initial_sync_limit: i64,
    pub history_sync_limit: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfReaderDocument {
    pub literature_id: String,
    pub title: String,
    pub absolute_path: String,
    pub file_name: String,
    pub total_pages: i64,
    pub has_text_layer: bool,
    pub indexed_pages: i64,
    pub index_complete: bool,
    pub index_source: String,
    pub ocr_ready: bool,
    pub cache_hit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfReadingState {
    pub literature_id: String,
    pub current_page: i64,
    pub total_pages: i64,
    pub zoom: f64,
    pub view_mode: String,
    pub fit_mode: String,
    pub rotation: i64,
    pub scroll_offset: f64,
    pub read_status: String,
    pub last_opened_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfReadingStateSaveInput {
    pub literature_id: String,
    pub current_page: i64,
    pub total_pages: i64,
    pub zoom: f64,
    pub view_mode: String,
    pub fit_mode: String,
    pub rotation: i64,
    pub scroll_offset: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfBookmark {
    pub id: String,
    pub literature_id: String,
    pub page_number: i64,
    pub label: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfBookmarkInput {
    pub literature_id: String,
    pub page_number: i64,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageTextInput {
    pub literature_id: String,
    pub page_number: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageText {
    pub literature_id: String,
    pub page_number: i64,
    pub content: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfOcrWord {
    pub text: String,
    pub confidence: f64,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfOcrPageLayer {
    pub literature_id: String,
    pub page_number: i64,
    pub words: Vec<PdfOcrWord>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfAnnotation {
    pub id: String,
    pub literature_id: String,
    pub page_number: i64,
    pub annotation_type: String,
    pub selected_text: String,
    pub content: String,
    pub color: String,
    pub position_json: String,
    pub bookmarked: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfAnnotationSaveInput {
    pub id: Option<String>,
    pub literature_id: String,
    pub page_number: i64,
    pub annotation_type: String,
    pub selected_text: String,
    pub content: String,
    pub color: Option<String>,
    pub position_json: Option<String>,
    #[serde(default)]
    pub bookmark_state: Option<bool>,
    #[serde(default)]
    pub bookmark_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfAnnotationBatchInput {
    pub literature_id: String,
    pub annotation_ids: Vec<String>,
    #[serde(default)]
    pub bookmark_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfSearchInput {
    pub literature_id: String,
    pub query: String,
    pub limit: Option<i64>,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfOcrIndexInput {
    pub literature_id: String,
    #[serde(default)]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfAutoOcrInput {
    pub literature_id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub priority_page: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfAutoOcrProgress {
    pub task_id: String,
    pub status: String,
    pub processed_pages: i64,
    pub total_pages: i64,
    pub page_number: i64,
    pub page_source: String,
    pub text_pages: i64,
    pub ocr_pages: i64,
    pub failed_pages: i64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfAutoOcrSummary {
    pub total_pages: i64,
    pub processed_pages: i64,
    pub text_pages: i64,
    pub ocr_pages: i64,
    pub failed_pages: i64,
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfSearchProgress {
    pub task_id: String,
    pub status: String,
    pub current_page: i64,
    pub total_pages: i64,
    pub message: String,
    pub hits: Vec<PdfSearchHit>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfSearchHit {
    pub page_number: i64,
    pub snippet: String,
}
