/** Largest file the app sends through `client.uploadFile`. */
export const FILE_UPLOAD_MAX_BYTES = 1024 ** 3;
export const FILE_UPLOAD_MAX_LABEL = "1 GB";
// Images sent to vision providers are read inline by the daemon.
export const IMAGE_UPLOAD_MAX_BYTES = 50 * 1024 * 1024;
