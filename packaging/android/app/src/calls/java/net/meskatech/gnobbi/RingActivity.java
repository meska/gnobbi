package net.meskatech.gnobbi;

import android.app.Activity;
import android.os.Build;
import android.os.Bundle;
import android.view.Gravity;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The full-screen incoming call, also over the lock screen: the caller and two buttons, nothing of the chats. */
public class RingActivity extends Activity {
    private static RingActivity open;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        RingService.Ring ring = RingService.ringing;
        if (ring == null) {
            finish();
            return;
        }
        open = this;
        if (Build.VERSION.SDK_INT >= 27) {
            setShowWhenLocked(true);
            setTurnScreenOn(true);
        } else {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON);
        }
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        int gap = (int) (24 * getResources().getDisplayMetrics().density);
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setGravity(Gravity.CENTER);
        page.setPadding(gap, gap, gap, gap);
        TextView name = text(ring.caller == null || ring.caller.isEmpty() ? getString(R.string.app_name) : ring.caller, 28);
        page.addView(name);
        TextView kind = text(getString(R.string.incoming_call), 16);
        kind.setPadding(0, gap / 3, 0, gap * 2);
        page.addView(kind);
        Button answer = new Button(this);
        answer.setText(R.string.answer_call);
        answer.setOnClickListener(v -> {
            startActivity(RingService.answerIntent(this, ring.push));
            finish();
        });
        page.addView(answer, new LinearLayout.LayoutParams(-1, -2));
        Button decline = new Button(this);
        decline.setText(R.string.decline_call);
        decline.setOnClickListener(v -> {
            startService(RingService.declineIntent(this));
            finish();
        });
        page.addView(decline, new LinearLayout.LayoutParams(-1, -2));
        setContentView(page);
    }

    private TextView text(String s, int sp) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextSize(sp);
        t.setGravity(Gravity.CENTER);
        return t;
    }

    static void close() {
        if (open != null) open.finish();
        open = null;
    }

    @Override
    protected void onDestroy() {
        if (open == this) open = null;
        super.onDestroy();
    }
}
