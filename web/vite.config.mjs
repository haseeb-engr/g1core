import react from "@vitejs/plugin-react";
export default { plugins: [react()], build: { target: "es2022", chunkSizeWarningLimit: 700 } };
