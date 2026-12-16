package com.powgrid.truswap;

import android.app.Activity;
import android.app.Fragment;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.webkit.PermissionRequest;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import java.io.ByteArrayInputStream;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;

public class TruChromeClient extends WebChromeClient {
    private final Activity activity;
    private PickerFragment fragment;

    public TruChromeClient(Activity activity) {
        this.activity = activity;
        try {
            this.fragment = (PickerFragment) activity.getFragmentManager().findFragmentByTag("TruFilePickerFragment");
            if (this.fragment == null) {
                this.fragment = new PickerFragment();
                activity.getFragmentManager().beginTransaction().add(this.fragment, "TruFilePickerFragment").commitAllowingStateLoss();
                activity.getFragmentManager().executePendingTransactions();
            }
        } catch (Throwable t) {
            this.fragment = null;
        }
    }

    public static void requestCameraPermission(final Activity activity) {
        if (activity == null) return;
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    if (activity.checkSelfPermission("android.permission.CAMERA") != 0) {
                        activity.requestPermissions(new String[]{"android.permission.CAMERA"}, 1001);
                    }
                } catch (Throwable ignored) {}
            }
        });
    }

    public static String getClipboardText(final Activity activity) {
        if (activity == null) return null;
        final java.util.concurrent.atomic.AtomicReference<String> result =
                new java.util.concurrent.atomic.AtomicReference<String>(null);
        final Runnable task = new Runnable() {
            @Override
            public void run() {
                try {
                    android.content.ClipboardManager cm =
                            (android.content.ClipboardManager) activity.getSystemService("clipboard");
                    if (cm == null || !cm.hasPrimaryClip()) return;
                    ClipData clip = cm.getPrimaryClip();
                    if (clip == null || clip.getItemCount() <= 0) return;
                    ClipData.Item item = clip.getItemAt(0);
                    if (item == null) return;
                    CharSequence cs = item.coerceToText(activity);
                    if (cs == null) return;
                    String s = cs.toString().trim();
                    if (!s.isEmpty()) {
                        result.set(s);
                    }
                } catch (Throwable t) {
                    android.util.Log.e("TRUSWAP", "getClipboardText error: " + t.getMessage(), t);
                }
            }
        };
        try {
            if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                task.run();
                return result.get();
            }
            final java.util.concurrent.CountDownLatch latch = new java.util.concurrent.CountDownLatch(1);
            activity.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        task.run();
                    } finally {
                        latch.countDown();
                    }
                }
            });
            latch.await(1500L, java.util.concurrent.TimeUnit.MILLISECONDS);
            return result.get();
        } catch (Throwable t) {
            android.util.Log.e("TRUSWAP", "getClipboardText dispatch failed: " + t.getMessage(), t);
            return null;
        }
    }

    public static boolean setClipboardText(final Activity activity, final String text) {
        if (activity == null || text == null) return false;
        final java.util.concurrent.atomic.AtomicBoolean ok =
                new java.util.concurrent.atomic.AtomicBoolean(false);
        final Runnable task = new Runnable() {
            @Override
            public void run() {
                try {
                    android.content.ClipboardManager cm =
                            (android.content.ClipboardManager) activity.getSystemService("clipboard");
                    if (cm == null) return;
                    ClipData clip = ClipData.newPlainText("TRUSWAP", text);
                    try {
                        android.content.ClipDescription desc = clip.getDescription();
                        if (desc != null) {
                            android.os.PersistableBundle extras = new android.os.PersistableBundle();
                            extras.putBoolean("android.content.extra.IS_SENSITIVE", true);
                            desc.setExtras(extras);
                        }
                    } catch (Throwable ignored) {}
                    cm.setPrimaryClip(clip);
                    ok.set(true);
                } catch (Throwable t) {
                    android.util.Log.e("TRUSWAP", "setClipboardText error: " + t.getMessage(), t);
                }
            }
        };
        try {
            if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                task.run();
                return ok.get();
            }
            final java.util.concurrent.CountDownLatch latch = new java.util.concurrent.CountDownLatch(1);
            activity.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        task.run();
                    } finally {
                        latch.countDown();
                    }
                }
            });
            latch.await(1500L, java.util.concurrent.TimeUnit.MILLISECONDS);
            return ok.get();
        } catch (Throwable t) {
            android.util.Log.e("TRUSWAP", "setClipboardText dispatch failed: " + t.getMessage(), t);
            return false;
        }
    }

    private static volatile boolean qrScanActive = false;

    public static void setQrScanActive(boolean active) {
        qrScanActive = active;
    }

    public static boolean setWindowSecureFlag(
            final Activity activity,
            final android.view.Window dialogWindow,
            final boolean enable) {
        final int FLAG_SECURE = 0x00002000;
        final java.util.concurrent.atomic.AtomicBoolean updated =
                new java.util.concurrent.atomic.AtomicBoolean(false);
        final Runnable task = new Runnable() {
            @Override
            public void run() {
                if (dialogWindow != null) {
                    try {
                        if (enable) {
                            dialogWindow.addFlags(FLAG_SECURE);
                        } else {
                            dialogWindow.clearFlags(FLAG_SECURE);
                        }
                        updated.set(true);
                    } catch (Throwable t) {
                        android.util.Log.e("TRUSWAP", "dialogWindow secure flag error: " + t.getMessage(), t);
                    }
                }
                if (activity != null) {
                    try {
                        android.view.Window win = activity.getWindow();
                        if (win != null) {
                            if (enable) {
                                win.addFlags(FLAG_SECURE);
                            } else {
                                win.clearFlags(FLAG_SECURE);
                            }
                            updated.set(true);
                        }
                    } catch (Throwable t) {
                        android.util.Log.e("TRUSWAP", "activity window secure flag error: " + t.getMessage(), t);
                    }
                }
            }
        };
        try {
            if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                task.run();
                return updated.get();
            }
            final java.util.concurrent.CountDownLatch latch = new java.util.concurrent.CountDownLatch(1);
            final Runnable latchedTask = new Runnable() {
                @Override
                public void run() {
                    try {
                        task.run();
                    } finally {
                        latch.countDown();
                    }
                }
            };
            if (activity != null) {
                activity.runOnUiThread(latchedTask);
            } else {
                new android.os.Handler(android.os.Looper.getMainLooper()).post(latchedTask);
            }
            latch.await(1500L, java.util.concurrent.TimeUnit.MILLISECONDS);
            return updated.get();
        } catch (Throwable t) {
            android.util.Log.e("TRUSWAP", "setWindowSecureFlag dispatch failed: " + t.getMessage(), t);
            return false;
        }
    }

    public static WebViewClient createLoopbackWebViewClient() {
        return new LoopbackWebViewClient();
    }

    private static final class LoopbackWebViewClient extends WebViewClient {
        @Override
        public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            Uri uri = request != null ? request.getUrl() : null;
            if (uri == null) return true;
            String scheme = uri.getScheme();
            String host = uri.getHost();
            String userInfo = uri.getUserInfo();
            int port = uri.getPort();
            boolean isLoopback = "http".equalsIgnoreCase(scheme)
                    && ("127.0.0.1".equalsIgnoreCase(host) || "localhost".equalsIgnoreCase(host))
                    && (userInfo == null || userInfo.isEmpty())
                    && port > 0;
            return !isLoopback;
        }

        @Override
        public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            Uri uri = request != null ? request.getUrl() : null;
            if (uri == null) {
                return new WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", null, new ByteArrayInputStream(new byte[0]));
            }
            String scheme = uri.getScheme();
            if ("data".equalsIgnoreCase(scheme) || "blob".equalsIgnoreCase(scheme)) {
                return null;
            }
            String host = uri.getHost();
            String userInfo = uri.getUserInfo();
            int port = uri.getPort();
            boolean isLoopback = "http".equalsIgnoreCase(scheme)
                    && ("127.0.0.1".equalsIgnoreCase(host) || "localhost".equalsIgnoreCase(host))
                    && (userInfo == null || userInfo.isEmpty())
                    && port > 0;
            if (!isLoopback) {
                return new WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", null, new ByteArrayInputStream(new byte[0]));
            }
            return null;
        }
    }

    @Override
    public void onPermissionRequest(final PermissionRequest request) {
        if (activity != null && request != null) {
            activity.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        Uri origin = request.getOrigin();
                        String[] requested = request.getResources();
                        boolean videoRequested = false;
                        boolean onlyVideo = requested != null && requested.length > 0;
                        if (onlyVideo) {
                            for (String res : requested) {
                                if (PermissionRequest.RESOURCE_VIDEO_CAPTURE.equals(res)) {
                                    videoRequested = true;
                                } else {
                                    onlyVideo = false;
                                }
                            }
                        }
                        if (qrScanActive && videoRequested && onlyVideo && origin != null
                                && "http".equalsIgnoreCase(origin.getScheme())
                                && ("127.0.0.1".equals(origin.getHost()) || "localhost".equals(origin.getHost()))) {
                            if (activity.checkSelfPermission("android.permission.CAMERA") == 0) {
                                request.grant(new String[]{ PermissionRequest.RESOURCE_VIDEO_CAPTURE });
                                return;
                            } else if (fragment != null) {
                                fragment.requestWebCameraPermission(request);
                                return;
                            } else {
                                activity.requestPermissions(new String[]{"android.permission.CAMERA"}, 1001);
                            }
                        }
                        request.deny();
                    } catch (Throwable t) {
                        try {
                            request.deny();
                        } catch (Throwable ignored) {}
                    }
                }
            });
        }
    }

    private static final String KEYSTORE_ALIAS = "truswap_hw_master_key";
    private static final Object KEYSTORE_LOCK = new Object();

    public static byte[] sealKeyWithAndroidKeyStore(byte[] keyToSeal) {
        if (keyToSeal == null || keyToSeal.length != 32) return null;
        synchronized (KEYSTORE_LOCK) {
            try {
                KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
                ks.load(null);
                if (!ks.containsAlias(KEYSTORE_ALIAS)) {
                    KeyGenerator kg = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
                    KeyGenParameterSpec spec = new KeyGenParameterSpec.Builder(
                        KEYSTORE_ALIAS,
                        KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT
                    )
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build();
                    kg.init(spec);
                    kg.generateKey();
                }
                SecretKey secretKey = (SecretKey) ks.getKey(KEYSTORE_ALIAS, null);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                cipher.init(Cipher.ENCRYPT_MODE, secretKey);
                byte[] result = null;
                try {
                    byte[] iv = cipher.getIV();
                    byte[] ciphertext = cipher.doFinal(keyToSeal);
                    result = new byte[iv.length + ciphertext.length];
                    System.arraycopy(iv, 0, result, 0, iv.length);
                    System.arraycopy(ciphertext, 0, result, iv.length, ciphertext.length);
                    java.util.Arrays.fill(iv, (byte) 0);
                    return result;
                } finally {
                    java.util.Arrays.fill(keyToSeal, (byte) 0);
                }
            } catch (Throwable t) {
                java.util.Arrays.fill(keyToSeal, (byte) 0);
                android.util.Log.e("TRUSWAP", "sealKeyWithAndroidKeyStore error: " + t.getMessage(), t);
                return null;
            }
        }
    }

    public static byte[] unsealKeyWithAndroidKeyStore(byte[] sealedBytes) {
        if (sealedBytes == null || sealedBytes.length < 12 + 16) return null;
        synchronized (KEYSTORE_LOCK) {
            try {
                KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
                ks.load(null);
                if (!ks.containsAlias(KEYSTORE_ALIAS)) return null;
                SecretKey secretKey = (SecretKey) ks.getKey(KEYSTORE_ALIAS, null);
                Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
                GCMParameterSpec spec = new GCMParameterSpec(128, sealedBytes, 0, 12);
                cipher.init(Cipher.DECRYPT_MODE, secretKey, spec);
                return cipher.doFinal(sealedBytes, 12, sealedBytes.length - 12);
            } catch (Throwable t) {
                android.util.Log.e("TRUSWAP", "unsealKeyWithAndroidKeyStore error: " + t.getMessage(), t);
                return null;
            }
        }
    }

    @Override
    public boolean onShowFileChooser(WebView webView, ValueCallback<Uri[]> filePathCallback, WebChromeClient.FileChooserParams fileChooserParams) {
        try {
            if (fragment == null && activity != null) {
                fragment = (PickerFragment) activity.getFragmentManager().findFragmentByTag("TruFilePickerFragment");
                if (fragment == null) {
                    fragment = new PickerFragment();
                    activity.getFragmentManager().beginTransaction().add(fragment, "TruFilePickerFragment").commitAllowingStateLoss();
                    activity.getFragmentManager().executePendingTransactions();
                }
            }
            if (fragment != null) {
                Intent intent = null;
                if (fileChooserParams != null) {
                    try {
                        intent = fileChooserParams.createIntent();
                    } catch (Throwable ignored) {}
                }
                if (intent == null) {
                    intent = new Intent(Intent.ACTION_GET_CONTENT);
                    intent.addCategory(Intent.CATEGORY_OPENABLE);
                    intent.setType("image/*");
                }
                fragment.startPick(filePathCallback, intent);
                return true;
            }
        } catch (Throwable t) {
            if (filePathCallback != null) {
                try {
                    filePathCallback.onReceiveValue(null);
                } catch (Throwable ignored) {}
                return true;
            }
        }
        return false;
    }

    public static class PickerFragment extends Fragment {
        private ValueCallback<Uri[]> callback;
        private PermissionRequest pendingCameraPermRequest;
        private static final int REQ_CODE = 49201;
        private static final int REQ_CAMERA_PERM = 49202;

        public void requestWebCameraPermission(PermissionRequest req) {
            if (pendingCameraPermRequest != null) {
                try {
                    pendingCameraPermRequest.deny();
                } catch (Throwable ignored) {}
                pendingCameraPermRequest = null;
            }
            pendingCameraPermRequest = req;
            try {
                requestPermissions(new String[]{"android.permission.CAMERA"}, REQ_CAMERA_PERM);
            } catch (Throwable t) {
                if (pendingCameraPermRequest != null) {
                    try {
                        pendingCameraPermRequest.deny();
                    } catch (Throwable ignored) {}
                    pendingCameraPermRequest = null;
                }
            }
        }

        @Override
        public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
            if (requestCode == REQ_CAMERA_PERM) {
                PermissionRequest req = pendingCameraPermRequest;
                pendingCameraPermRequest = null;
                if (req != null) {
                    try {
                        boolean granted = grantResults != null && grantResults.length > 0 && grantResults[0] == 0;
                        if (granted && qrScanActive) {
                            req.grant(new String[]{ PermissionRequest.RESOURCE_VIDEO_CAPTURE });
                        } else {
                            req.deny();
                        }
                    } catch (Throwable ignored) {}
                }
                return;
            }
            super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        }

        @Override
        public void onDestroy() {
            if (pendingCameraPermRequest != null) {
                try {
                    pendingCameraPermRequest.deny();
                } catch (Throwable ignored) {}
                pendingCameraPermRequest = null;
            }
            if (callback != null) {
                try {
                    callback.onReceiveValue(null);
                } catch (Throwable ignored) {}
                callback = null;
            }
            super.onDestroy();
        }

        public void startPick(ValueCallback<Uri[]> cb, Intent intent) {
            if (this.callback != null) {
                try {
                    this.callback.onReceiveValue(null);
                } catch (Throwable ignored) {}
            }
            this.callback = cb;
            try {
                startActivityForResult(Intent.createChooser(intent, "Select QR Code Image"), REQ_CODE);
            } catch (Throwable t) {
                if (this.callback != null) {
                    try {
                        this.callback.onReceiveValue(null);
                    } catch (Throwable ignored) {
                    } finally {
                        this.callback = null;
                    }
                }
            }
        }

        @Override
        public void onActivityResult(int requestCode, int resultCode, Intent data) {
            if (requestCode == REQ_CODE) {
                Uri[] results = null;
                if (resultCode == Activity.RESULT_OK && data != null) {
                    if (data.getData() != null) {
                        results = new Uri[] { data.getData() };
                    } else if (data.getClipData() != null) {
                        ClipData clip = data.getClipData();
                        int count = clip.getItemCount();
                        results = new Uri[count];
                        for (int i = 0; i < count; i++) {
                            results[i] = clip.getItemAt(i).getUri();
                        }
                    }
                }
                if (callback != null) {
                    try {
                        callback.onReceiveValue(results);
                    } catch (Throwable ignored) {}
                    callback = null;
                }
            }
            super.onActivityResult(requestCode, resultCode, data);
        }
    }
}
