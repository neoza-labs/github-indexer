# Advisory PR reviews

Configure Actions secrets MISTRAL_API_KEY for automatic review and GEMINI_API_KEY
for independent deep review. Each works separately. GEMINI_MODEL overrides
gemini-4-carbon. Enable only after approving external processing of source diffs,
which can contain sensitive data. Missing keys emit Actions warnings.

After merge, open a same-repository non-draft PR or mark a draft ready. Expect one
Mistral comment. Pushes do not retrigger it. On an open same-repository PR, a member,
owner or collaborator with write access can comment exactly `/second-opinion`
to request Gemini, including on drafts. The command workflow must be on the default
branch. Check Actions for provider failures. Keep the job optional.

Both read GitHub file patches up to 60,000 characters, excluding lockfiles and
minified JS/CSS. Missing patches or truncation flag partial coverage. Empty patches
and stale heads skip posting. Never check out PR code in this privileged workflow.

Run `python3 .github/scripts/check_ai_review.py` for offline checks.
