"""제어 서버 클라이언트(실험용 Python). 기기 인증서로 TLS 상호 인증을 하고, 서버 인증서는 CA와 주소로 확인한다."""
import http.client
import json
import ssl


class ControlRejected(Exception):
    def __init__(self, status, reason):
        super().__init__(f"{status} {reason}")
        self.status, self.reason = status, reason


class ControlClient:
    def __init__(self, host, port, cert, key, ca, timeout=5.0):
        self.host, self.port, self.timeout = host, port, timeout
        self.context = ssl.create_default_context(ssl.Purpose.SERVER_AUTH, cafile=ca)
        self.context.minimum_version = ssl.TLSVersion.TLSv1_3
        self.context.load_cert_chain(cert, key)

    def request(self, method, path, body=None):
        connection = http.client.HTTPSConnection(self.host, self.port, context=self.context, timeout=self.timeout)
        try:
            data = None if body is None else json.dumps(body).encode()
            headers = {} if data is None else {"Content-Type": "application/json"}
            connection.request(method, path, body=data, headers=headers)
            response = connection.getresponse()
            data = response.read()
        finally:
            connection.close()
        try:
            result = json.loads(data)
        except ValueError:
            result = None
        if response.status != 200 or not isinstance(result, dict):
            raise ControlRejected(response.status, result.get("error") if isinstance(result, dict) else None)
        return result

    def open_session(self, peer):
        return self.request("POST", "/sessions", {"peer": peer})

    def put_offer(self, session, offer):
        self.request("PUT", f"/sessions/{session}/offer", offer)

    def get_offer(self, session):
        return self.request("GET", f"/sessions/{session}/offer")["offer"]

    def stats(self):
        return self.request("GET", "/stats")
