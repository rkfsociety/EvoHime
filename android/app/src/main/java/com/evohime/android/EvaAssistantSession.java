package com.evohime.android;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.service.voice.VoiceInteractionSession;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.Locale;

/**
 * Small, permission-gated overlay. Recognition is delegated to the installed
 * system recognition service; all model/tool requests remain in MainActivity
 * and its existing NativeBridge/Core queue.
 */
final class EvaAssistantSession extends VoiceInteractionSession implements RecognitionListener {
    private final Context context;
    private SpeechRecognizer recognizer;
    private TextView status;
    private boolean listening;

    EvaAssistantSession(Context context) {
        super(context);
        this.context = context;
    }

    private int dp(int value) {
        return Math.round(context.getResources().getDisplayMetrics().density * value);
    }

    private void updateStatus(String value) {
        if (status != null) status.setText(value);
    }

    @Override public View onCreateContentView() {
        LinearLayout root = new LinearLayout(context);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(20), dp(18), dp(20), dp(18));
        GradientDrawable background = new GradientDrawable(
            GradientDrawable.Orientation.TL_BR,
            new int[]{0xff22374b, 0xff28253e}
        );
        background.setCornerRadius(dp(24));
        root.setBackground(background);
        TextView heading = new TextView(context);
        heading.setText("Ева · голосовой помощник");
        heading.setTextSize(20);
        heading.setTextColor(Color.WHITE);
        root.addView(heading);
        status = new TextView(context);
        status.setText("Готова слушать");
        status.setTextColor(0xffcbd9ed);
        status.setTextSize(15);
        status.setPadding(0, dp(12), 0, dp(14));
        root.addView(status);
        LinearLayout actions = new LinearLayout(context);
        actions.setGravity(Gravity.CENTER_VERTICAL);
        Button listen = new Button(context);
        listen.setText("Слушать");
        listen.setOnClickListener(v -> beginListening());
        actions.addView(listen, new LinearLayout.LayoutParams(0, dp(52), 1));
        Button open = new Button(context);
        open.setText("Открыть Еву");
        open.setOnClickListener(v -> openEva(""));
        actions.addView(open, new LinearLayout.LayoutParams(0, dp(52), 1));
        root.addView(actions);
        Button close = new Button(context);
        close.setText("Закрыть");
        close.setOnClickListener(v -> finish());
        root.addView(close);
        return root;
    }

    @Override public void onShow(Bundle args, int flags) {
        super.onShow(args, flags);
        beginListening();
    }

    private void beginListening() {
        if (listening) return;
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            updateStatus("Разрешите микрофон в настройках Евы.");
            return;
        }
        if (!SpeechRecognizer.isRecognitionAvailable(context)) {
            updateStatus("На устройстве нет доступной службы распознавания речи.");
            return;
        }
        disposeRecognizer();
        try {
            recognizer = SpeechRecognizer.createSpeechRecognizer(context);
            recognizer.setRecognitionListener(this);
            Intent request = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
            request.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
            request.putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag());
            request.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
            listening = true;
            updateStatus("Слушаю…");
            recognizer.startListening(request);
        } catch (RuntimeException e) {
            disposeRecognizer();
            updateStatus("Не удалось запустить распознавание речи.");
        }
    }

    private void disposeRecognizer() {
        listening = false;
        if (recognizer != null) {
            recognizer.cancel();
            recognizer.destroy();
            recognizer = null;
        }
    }

    private void openEva(String spokenText) {
        disposeRecognizer();
        Intent intent = new Intent(context, MainActivity.class);
        intent.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        if (!spokenText.isEmpty()) {
            intent.setAction(AssistantPrompt.ACTION);
            intent.putExtra(AssistantPrompt.EXTRA_TEXT, spokenText);
        }
        try {
            startVoiceActivity(intent);
            finish();
        } catch (RuntimeException e) {
            updateStatus("Не удалось открыть Еву. Запустите приложение вручную.");
        }
    }

    @Override public void onHide() {
        disposeRecognizer();
        super.onHide();
    }

    @Override public void onDestroy() {
        disposeRecognizer();
        super.onDestroy();
    }

    @Override public void onReadyForSpeech(Bundle params) { updateStatus("Говорите…"); }
    @Override public void onBeginningOfSpeech() { updateStatus("Распознаю речь…"); }
    @Override public void onRmsChanged(float rmsdB) {}
    @Override public void onBufferReceived(byte[] buffer) {}
    @Override public void onEndOfSpeech() { updateStatus("Обрабатываю речь…"); }
    @Override public void onError(int error) {
        disposeRecognizer();
        updateStatus("Речь не распознана. Нажмите «Слушать» для повтора.");
    }
    @Override public void onResults(Bundle results) {
        ArrayList<String> alternatives = results == null ? null :
            results.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        String prompt = AssistantPrompt.normalize(
            alternatives == null || alternatives.isEmpty() ? "" : alternatives.get(0));
        if (prompt.isEmpty()) {
            disposeRecognizer();
            updateStatus("Не удалось распознать запрос. Попробуйте ещё раз.");
        } else {
            openEva(prompt);
        }
    }
    @Override public void onPartialResults(Bundle partialResults) {
        ArrayList<String> alternatives = partialResults == null ? null :
            partialResults.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (alternatives != null && !alternatives.isEmpty()) {
            String partial = AssistantPrompt.normalize(alternatives.get(0));
            if (!partial.isEmpty()) updateStatus(partial);
        }
    }
    @Override public void onEvent(int eventType, Bundle params) {}
}
