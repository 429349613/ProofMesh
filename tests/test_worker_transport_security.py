import pytest

from proofmesh.worker import VerifierWorker


def test_worker_rejects_remote_plain_http_when_token_is_configured(tmp_path):
    with pytest.raises(ValueError, match="verifier Worker requires an HTTPS Host"):
        VerifierWorker(
            "http://host.example",
            token="worker-secret",
            backend="mock",
            selfcheck_interval=0,
            project_dir=tmp_path,
            sandbox_external=True,
        )


def test_worker_allows_loopback_plain_http_for_local_testing(tmp_path):
    worker = VerifierWorker(
        "http://127.0.0.1:8788",
        token="worker-secret",
        backend="mock",
        selfcheck_interval=0,
        project_dir=tmp_path,
        sandbox_external=True,
    )
    assert worker.url == "http://127.0.0.1:8788"


def test_worker_preserves_admission_https_requirement_without_token(tmp_path):
    with pytest.raises(ValueError, match="verifier admission requires an HTTPS Host"):
        VerifierWorker(
            "http://host.example",
            token="",
            admission=True,
            backend="mock",
            selfcheck_interval=0,
            project_dir=tmp_path,
            sandbox_external=True,
        )
