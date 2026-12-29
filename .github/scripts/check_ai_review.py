import json
from unittest.mock import patch
import ai_review as ai

pr = {"head": {"sha": "abc", "repo": {"full_name": "test"}}, "number": 1,
      "state": "open", "draft": False, "changed_files": 2}
reply = {"choices": [{"finish_reason": "stop", "message": {"content": "OK"}}]}
files = [{"filename": "app.py", "patch": "+code"}, {"filename": "x/yarn.lock", "patch": "skip"}]
command = {"issue": pr, "comment": {"body": "/second-opinion", "user": {"login": "dev"}}}


def check(event: dict, responses: list, provider: str = "") -> None:
    with patch.dict(ai.env, dict.fromkeys(["GITHUB_EVENT_PATH", "GH_TOKEN", "GITHUB_REPOSITORY",
                                           "MISTRAL_API_KEY", "GEMINI_API_KEY"], "test")), \
         patch.object(ai.Path, "read_text", return_value=json.dumps(event)), \
         patch.object(ai, "request", side_effect=[json.dumps(r) for r in responses]) as call:
        ai.main()
        assert call.call_count == len(responses)
        if provider:
            model = call.call_args_list[-3].args
            assert provider in model[0]
            assert model[2]["messages"][1]["content"] == '\nFile: "app.py"\n+code\n'
            assert call.call_args.args[0].endswith("/issues/1/comments")


normal = [pr, files, pr, reply, pr, {}]
check({"pull_request": pr}, normal, "mistral.ai")
check(command, [{"permission": "write"}, *normal], "googleapis")
check(command, [{"permission": "read"}])
check({"pull_request": pr}, [pr, files, {"head": {"sha": "new"}}])
