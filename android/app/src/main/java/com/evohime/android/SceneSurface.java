package com.evohime.android;

import android.graphics.*;
import android.graphics.drawable.Drawable;

/** Right-aligned, aspect-preserving artwork with a quiet text column and glass edge. */
final class SceneSurface extends Drawable {
    private final Bitmap art;
    private final float radius;
    private final int edge;
    private final boolean banner;
    private final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG|Paint.FILTER_BITMAP_FLAG);
    private final RectF frame=new RectF(),image=new RectF();
    private final Path clip=new Path();
    private Shader shade;
    SceneSurface(Bitmap art,float radius,int edge,boolean banner){
        this.art=art;
        this.radius=radius;
        this.edge=edge;
        this.banner=banner;
    }
    @Override protected void onBoundsChange(Rect b){
        if(b.isEmpty())return;
        frame.set(b);
        frame.inset(1,1);
        clip.reset();
        clip.addRoundRect(frame,radius,radius,Path.Direction.CW);
        float h=Math.min(b.height(),b.width()*(banner?.44f:.24f));
        float w=h*art.getWidth()/art.getHeight();
        float right=b.right+Math.max(0,w-b.width())*.10f;
        image.set(right-w,b.top,right,b.top+h);
        shade=new LinearGradient(b.left,0,b.right,0,
            new int[]{0xff0a1828,0xda0b1929,banner?0x080a1525:0x66071525},
            new float[]{0,.39f,.79f},Shader.TileMode.CLAMP);
    }
    @Override public void draw(Canvas c){
        if(frame.isEmpty())return;
        c.save();
        c.clipPath(clip);
        c.drawColor(0xff0c1929);
        c.drawBitmap(art,null,image,paint);
        paint.setShader(shade);
        c.drawRect(frame,paint);
        paint.setShader(null);
        c.restore();
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(1.5f);
        paint.setColor(edge);
        c.drawRoundRect(frame,radius,radius,paint);
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(Color.WHITE);
    }
    @Override public void setAlpha(int alpha){paint.setAlpha(alpha);}
    @Override public void setColorFilter(ColorFilter filter){paint.setColorFilter(filter);}
    @Override public int getOpacity(){return PixelFormat.TRANSLUCENT;}
}
