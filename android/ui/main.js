// Calls into sahai-core through the Tauri commands in src-tauri/src/lib.rs.
const { invoke } = window.__TAURI__.core;

const result = document.getElementById("result");
document.getElementById("server").addEventListener("submit", async (event) => {
  event.preventDefault();
  const input = document.getElementById("address").value;
  try {
    result.textContent = `接続先: ${await invoke("server_address", { input })}`;
    result.className = "";
  } catch (error) {
    result.textContent = String(error);
    result.className = "error";
  }
});
