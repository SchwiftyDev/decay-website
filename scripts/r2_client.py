#!/usr/bin/env python3
"""Minimal R2 (S3) client: PUT, GET, DELETE and an exact listing.

Shared by `publish_site.py`, which writes the rendered site, and
`cloudflare_guard.py`, which counts what is in each bucket. The listing is the
authoritative count: `wrangler r2 bucket info` reports `object_count: 0` for a
bucket that just took 27 PUTs, so a cap check built on it can pass while the
bucket is over cap. That is a gate that cannot fail, which is why this module
exists rather than a regex over Wrangler's output.

Credentials are the ignored `.env.cloudflare` file: `R2_ENDPOINT`,
`R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`.
"""

from __future__ import annotations

import hashlib
import hmac
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ElementTree
from datetime import datetime, timezone

REGION = "auto"
NAMESPACE = {"s3": "http://s3.amazonaws.com/doc/2006-03-01/"}


def _sign(key: bytes, message: str) -> bytes:
    return hmac.new(key, message.encode(), hashlib.sha256).digest()


class R2:
    """The subset of the S3 API both tools need."""

    def __init__(self, endpoint: str, access_key: str, secret_key: str) -> None:
        self.base = endpoint.rstrip("/")
        self.host = urllib.parse.urlsplit(self.base).netloc
        self.access_key = access_key
        self.secret_key = secret_key

    def _call(
        self,
        method: str,
        key: str = "",
        body: bytes = b"",
        query: str = "",
        content_type: str | None = None,
    ) -> tuple[int, bytes]:
        now = datetime.now(timezone.utc)
        amz_date = now.strftime("%Y%m%dT%H%M%SZ")
        date_stamp = now.strftime("%Y%m%d")
        path = "/" + urllib.parse.quote(key, safe="/") if key else "/"
        payload_hash = hashlib.sha256(body).hexdigest()
        headers = {
            "host": self.host,
            "x-amz-content-sha256": payload_hash,
            "x-amz-date": amz_date,
        }
        if content_type:
            headers["content-type"] = content_type
        names = sorted(headers)
        canonical_headers = "".join(f"{name}:{headers[name]}\n" for name in names)
        signed_headers = ";".join(names)
        canonical_request = "\n".join(
            [method, path, query, canonical_headers, signed_headers, payload_hash]
        )
        scope = f"{date_stamp}/{REGION}/s3/aws4_request"
        string_to_sign = "\n".join(
            [
                "AWS4-HMAC-SHA256",
                amz_date,
                scope,
                hashlib.sha256(canonical_request.encode()).hexdigest(),
            ]
        )
        signing_key = _sign(
            _sign(_sign(_sign(("AWS4" + self.secret_key).encode(), date_stamp), REGION), "s3"),
            "aws4_request",
        )
        signature = hmac.new(signing_key, string_to_sign.encode(), hashlib.sha256).hexdigest()
        authorization = (
            f"AWS4-HMAC-SHA256 Credential={self.access_key}/{scope}, "
            f"SignedHeaders={signed_headers}, Signature={signature}"
        )
        url = f"{self.base}{path}" + (f"?{query}" if query else "")
        request = urllib.request.Request(url, data=body or None, method=method)
        for name in names:
            if name != "host":
                request.add_header(name, headers[name])
        request.add_header("authorization", authorization)
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return response.status, response.read()
        except urllib.error.HTTPError as error:
            return error.code, error.read()

    def put(self, bucket: str, key: str, body: bytes, content_type: str = "text/html; charset=utf-8") -> int:
        status, _ = self._call(
            "PUT", f"{bucket}/{key}", body, content_type=content_type
        )
        return status

    def get(self, bucket: str, key: str) -> tuple[int, bytes]:
        return self._call("GET", f"{bucket}/{key}")

    def delete(self, bucket: str, key: str) -> int:
        status, _ = self._call("DELETE", f"{bucket}/{key}")
        return status

    def list_objects(self, bucket: str) -> list[tuple[str, int, datetime]]:
        """Every key in the bucket with its size and last write, across all pages.

        The timestamp is the one fact the backup age check needs, and it is only in the listing:
        `decay-backups` may hold an object nobody may read the body of.
        """
        found: list[tuple[str, int, datetime]] = []
        token = ""
        while True:
            query = "list-type=2"
            if token:
                query += "&continuation-token=" + urllib.parse.quote(token, safe="")
            status, body = self._call("GET", bucket, query=query)
            if status != 200:
                raise RuntimeError(f"list {bucket} failed with HTTP {status}: {body[:200]!r}")
            root = ElementTree.fromstring(body)
            for contents in root.findall("s3:Contents", NAMESPACE):
                name = contents.findtext("s3:Key", namespaces=NAMESPACE)
                size = contents.findtext("s3:Size", namespaces=NAMESPACE)
                when = contents.findtext("s3:LastModified", namespaces=NAMESPACE)
                if name:
                    stamp = datetime.fromisoformat(when.replace("Z", "+00:00")) if when else None
                    found.append((name, int(size or 0), stamp))
            token = root.findtext("s3:NextContinuationToken", namespaces=NAMESPACE) or ""
            if root.findtext("s3:IsTruncated", namespaces=NAMESPACE) != "true" or not token:
                return found

    def keys(self, bucket: str) -> list[str]:
        return [key for key, _, _ in self.list_objects(bucket)]
