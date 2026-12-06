//! Tool registry for the extracted VCS tool set.

use std::sync::Arc;

use crate::Tool;
use crate::git::{
    GitAddTool, GitBranchTool, GitCheckoutTool, GitCherryPickTool, GitCloneTool, GitCommitTool,
    GitDiffTool, GitFetchTool, GitLogTool, GitMergeTool, GitPullTool, GitPushTool, GitRemoteTool,
    GitResetTool, GitShowTool, GitStashTool, GitStatusTool, GitTagTool,
};
use crate::github::{
    GitHubCloseIssueTool, GitHubCommentIssueTool, GitHubCreateIssueTool, GitHubCreatePrTool,
    GitHubGetActionsTool, GitHubGetIssueTool, GitHubGetPrTool, GitHubListIssuesTool,
    GitHubListPrsTool, GitHubMergePrTool, GitHubReplyReviewThreadTool,
    GitHubResolveReviewThreadTool, GitHubReviewPrTool,
};
use crate::gitlab::{
    GitLabApproveMrTool, GitLabCancelJobTool, GitLabCancelPipelineTool, GitLabCloseIssueTool,
    GitLabCommentIssueTool, GitLabCreateIssueTool, GitLabCreateMrTool, GitLabGetIssueTool,
    GitLabGetJobLogTool, GitLabGetJobTool, GitLabGetMrTool, GitLabGetPipelineTool,
    GitLabListIssuesTool, GitLabListJobsTool, GitLabListMrsTool, GitLabListPipelinesTool,
    GitLabMergeMrTool, GitLabReplyToDiscussionTool, GitLabResolveDiscussionTool,
    GitLabRetryJobTool, GitLabRetryPipelineTool,
};

/// Build a `Vec<Arc<dyn Tool>>` holding one instance of each listed tool type.
macro_rules! tool_list {
    ($($tool:path),+ $(,)?) => {
        vec![$( Arc::new($tool) as Arc<dyn Tool> ),+]
    };
}

/// Build the list of all extracted VCS tools, in registration order.
///
/// # Returns
///
/// One `Arc<dyn Tool>` per VCS tool; tool names are unique.
#[must_use]
pub fn create_vcs_registry() -> Vec<Arc<dyn Tool>> {
    tool_list! {
        GitHubListIssuesTool,
        GitHubGetIssueTool,
        GitHubCreateIssueTool,
        GitHubCommentIssueTool,
        GitHubCloseIssueTool,
        GitHubListPrsTool,
        GitHubGetPrTool,
        GitHubCreatePrTool,
        GitHubMergePrTool,
        GitHubReviewPrTool,
        GitHubReplyReviewThreadTool,
        GitHubResolveReviewThreadTool,
        GitHubGetActionsTool,
        // --- Git local workspace tools (Milestone 1) ---
        GitStatusTool,
        GitLogTool,
        GitDiffTool,
        GitBranchTool,
        GitShowTool,
        GitRemoteTool,
        GitTagTool,
        // --- Git local workspace tools (Milestone 2) ---
        GitAddTool,
        GitResetTool,
        GitCheckoutTool,
        GitCommitTool,
        GitStashTool,
        GitCherryPickTool,
        // --- Git local workspace tools (Milestone 3) ---
        GitPushTool,
        GitPullTool,
        GitFetchTool,
        GitCloneTool,
        // --- Git local workspace tools (Milestone 4) ---
        GitMergeTool,
        GitLabListIssuesTool,
        GitLabGetIssueTool,
        GitLabCreateIssueTool,
        GitLabCommentIssueTool,
        GitLabCloseIssueTool,
        GitLabListMrsTool,
        GitLabGetMrTool,
        GitLabCreateMrTool,
        GitLabMergeMrTool,
        GitLabApproveMrTool,
        GitLabReplyToDiscussionTool,
        GitLabResolveDiscussionTool,
        GitLabListPipelinesTool,
        GitLabGetPipelineTool,
        GitLabListJobsTool,
        GitLabGetJobTool,
        GitLabGetJobLogTool,
        GitLabRetryJobTool,
        GitLabCancelJobTool,
        GitLabRetryPipelineTool,
        GitLabCancelPipelineTool,
    }
}
